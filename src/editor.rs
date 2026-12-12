mod capture;
mod cli;
mod detect;
mod evidence;
mod herdr;
mod inject;
mod kitty;
#[cfg(test)]
mod live;
mod nvim;
mod probe;
mod process;
#[cfg(target_os = "linux")]
mod procfs;
#[cfg(any(test, not(target_os = "linux")))]
mod ps;
mod rex;
mod safety;
mod screen;
mod tmux;
mod wezterm;
mod zellij;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cli::SystemCli;
use detect::{Environment, Layer, MultiplexerKind, ProcessEnvironment, detect};
use evidence::{OnDisk, neovim_socket};
use herdr::Herdr;
use inject::{Failure, inject};
use kitty::Kitty;
use nvim::{Rpc, RpcError, Socket};
use probe::{
    Candidate, Choice, Editor, EditorKind, LoadedFiles, Multiplexer, Refusal, Wanted, candidates,
    choose, own_pane, survey,
};
use process::{Pid, ProcessTable, ancestors};
use rex::Rex;
use safety::recheck;
use screen::Screen;
use tmux::Tmux;
use wezterm::Wezterm;
use zellij::Zellij;

use crate::follow::{Gate, Request};
use crate::inverse::{Editors, Inverse};
use crate::synctex::SourceLocation;

#[cfg(target_os = "linux")]
fn system_processes() -> anyhow::Result<impl ProcessTable> {
    Ok(procfs::Procfs::default())
}

#[cfg(not(target_os = "linux"))]
fn system_processes() -> anyhow::Result<impl ProcessTable> {
    ps::Ps::read()
}

#[derive(Debug)]
pub enum Jumped {
    Sent(String),
    NotChosen(Choice),
    Failed(String, Failure),
    Unavailable(String),
}

impl Jumped {
    pub fn status(&self, place: &str) -> String {
        match self {
            Self::Sent(label) => format!("→ {label} · {place}"),
            Self::NotChosen(choice) => choice.status(place).unwrap_or_default(),
            Self::Failed(_, Failure::Refused(Refusal::PathNeedsRpc)) => {
                format!("{place} · path needs RPC")
            }
            Self::Failed(label, failure) => format!("{place} · {label} {failure}"),
            Self::Unavailable(reason) => format!("{place} · {reason}"),
        }
    }
}

const PLAIN_LABEL: &str = "nvim (rpc)";
const SCAN_EVERY: Duration = Duration::from_secs(2);
const CAPTURE_EVERY: Duration = Duration::from_millis(500);
const CAPTURE_AT_MOST_EVERY: Duration = Duration::from_secs(2);
const SURVEY_AT_MOST_EVERY: Duration = Duration::from_secs(8);

type Watched = Arc<Mutex<HashSet<PathBuf>>>;

fn rpc_target(file: &Path) -> PathBuf {
    std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf())
}

fn deliver(
    multiplexer: &impl Multiplexer,
    table: &impl ProcessTable,
    own: Option<&str>,
    candidate: &Candidate,
    at: &SourceLocation,
    rpc: &impl Rpc,
) -> Result<(), Failure> {
    if let (EditorKind::Neovim, Some(socket)) = (candidate.editor.kind, &candidate.editor.socket) {
        recheck(multiplexer, table, own, candidate)?;
        match rpc.jump(socket, &rpc_target(&at.file), at.line) {
            Ok(()) => {
                let _ = multiplexer.reveal(&candidate.pane.id);
                return Ok(());
            }
            Err(RpcError::Failed(failure)) => return Err(failure),
            Err(RpcError::Unreachable(_)) => {}
        }
    }
    inject(multiplexer, table, own, candidate, at)
}

pub fn jump_with(
    multiplexer: &impl Multiplexer,
    table: &impl ProcessTable,
    own: Option<&str>,
    wanted: Wanted<'_>,
    loaded: &impl LoadedFiles,
    rpc: &impl Rpc,
) -> Jumped {
    let Ok(verdicts) = survey(multiplexer, table, own) else {
        return Jumped::NotChosen(Choice::NoEditor);
    };
    let found = candidates(multiplexer.kind(), &verdicts);
    match choose(found, wanted, own_pane(&verdicts), loaded) {
        Choice::Editor(candidate) => {
            match deliver(multiplexer, table, own, &candidate, wanted.at, rpc) {
                Ok(()) => Jumped::Sent(candidate.label()),
                Err(failure) => Jumped::Failed(candidate.label(), failure),
            }
        }
        unchosen => Jumped::NotChosen(unchosen),
    }
}

fn plain_neovims(table: &impl ProcessTable) -> Vec<(Editor, PathBuf)> {
    let own_uid = table.own_uid();
    table
        .foreground_leaders()
        .into_iter()
        .filter(|leader| {
            Some(leader.uid) == own_uid
                && EditorKind::of_program(&leader.program) == Some(EditorKind::Neovim)
        })
        .filter_map(|leader| {
            let socket = neovim_socket(table, leader.pid())?;
            let editor = Editor {
                kind: EditorKind::Neovim,
                socket: Some(socket.clone()),
                identity: leader.identity,
                via: None,
            };
            Some((editor, socket))
        })
        .collect()
}

pub fn jump_plain(
    table: &impl ProcessTable,
    wanted: Wanted<'_>,
    loaded: &impl LoadedFiles,
    rpc: &impl Rpc,
) -> Jumped {
    let found = plain_neovims(table);
    let holding: Vec<&(Editor, PathBuf)> = found
        .iter()
        .filter(|(editor, _)| loaded.holds(editor, &wanted.at.file))
        .collect();
    let chosen = if holding.is_empty() {
        found
            .iter()
            .filter(|(editor, _)| {
                wanted
                    .inputs
                    .iter()
                    .any(|input| loaded.holds(editor, input))
            })
            .collect()
    } else {
        holding
    };
    let socket = match chosen.as_slice() {
        [] => return Jumped::NotChosen(Choice::NoEditor),
        [(_, socket)] => socket,
        tied => return Jumped::NotChosen(Choice::Tie(tied.len())),
    };
    let label = PLAIN_LABEL.to_owned();
    match rpc.jump(socket, &rpc_target(&wanted.at.file), wanted.at.line) {
        Ok(()) => Jumped::Sent(label),
        Err(RpcError::Failed(failure)) => Jumped::Failed(label, failure),
        Err(RpcError::Unreachable(error)) => Jumped::Failed(label, Failure::Send(error)),
    }
}

fn neovims_holding(
    table: &impl ProcessTable,
    loaded: &impl LoadedFiles,
    inputs: &[PathBuf],
) -> Vec<PathBuf> {
    plain_neovims(table)
        .into_iter()
        .filter(|(editor, _)| inputs.iter().any(|input| loaded.holds(editor, input)))
        .map(|(_, socket)| socket)
        .collect()
}

fn watch(
    socket: PathBuf,
    watched: &Watched,
    on_request: &Arc<impl Fn(Request) + Send + Sync + 'static>,
) {
    if !watched
        .lock()
        .is_ok_and(|mut set| set.insert(socket.clone()))
    {
        return;
    }
    let watched = Arc::clone(watched);
    let on_request = Arc::clone(on_request);
    thread::spawn(move || {
        let _ = nvim::follow(&socket, |file, line| {
            on_request(Request {
                file,
                line,
                editor: Some("nvim"),
            });
        });
        if let Ok(mut set) = watched.lock() {
            set.remove(&socket);
        }
    });
}

fn follow_neovims(pdf: Arc<Mutex<PathBuf>>, on_request: impl Fn(Request) + Send + Sync + 'static) {
    let on_request = Arc::new(on_request);
    let watched = Watched::default();
    thread::spawn(move || {
        let mut current = PathBuf::new();
        let mut inverse = Inverse::new(&current, Box::new(Jumper::default()));
        loop {
            if let Ok(path) = pdf.lock()
                && *path != current
            {
                current.clone_from(&path);
                inverse = Inverse::new(&current, Box::new(Jumper::default()));
            }
            let inputs: Vec<PathBuf> = inverse
                .synctex()
                .map(|(synctex, _)| synctex.inputs().map(Path::to_path_buf).collect())
                .unwrap_or_default();
            if let Ok(table) = system_processes() {
                let loaded = OnDisk::new(&table, &ProcessEnvironment);
                for socket in neovims_holding(&table, &loaded, &inputs) {
                    watch(socket, &watched, &on_request);
                }
            }
            thread::sleep(SCAN_EVERY);
        }
    });
}

fn helix_panes(
    multiplexer: &impl Multiplexer,
    table: &impl ProcessTable,
    own: Option<&str>,
) -> Vec<(String, PathBuf)> {
    let Ok(verdicts) = survey(multiplexer, table, own) else {
        return Vec::new();
    };
    candidates(multiplexer.kind(), &verdicts)
        .into_iter()
        .filter(|candidate| candidate.editor.kind == EditorKind::Helix)
        .filter_map(|candidate| {
            Some((candidate.pane.id, table.cwd(candidate.editor.identity.pid)?))
        })
        .collect()
}

struct Watch {
    cwd: PathBuf,
    seen: Option<Request>,
    every: Duration,
    due: Instant,
}

#[derive(Default)]
struct HelixPanes {
    panes: HashMap<String, Watch>,
    survey_every: Duration,
}

impl HelixPanes {
    fn survey(
        &mut self,
        multiplexer: &impl Multiplexer,
        table: &impl ProcessTable,
        own: Option<&str>,
        now: Instant,
    ) -> bool {
        let found = helix_panes(multiplexer, table, own);
        let same = !found.is_empty()
            && found.len() == self.panes.len()
            && found.iter().all(|(pane, _)| self.panes.contains_key(pane));
        self.panes
            .retain(|pane, _| found.iter().any(|(id, _)| id == pane));
        for (pane, cwd) in found {
            self.panes
                .entry(pane)
                .and_modify(|watch| watch.cwd.clone_from(&cwd))
                .or_insert(Watch {
                    cwd,
                    seen: None,
                    every: CAPTURE_EVERY,
                    due: now,
                });
        }
        self.survey_every = if same {
            (self.survey_every * 2).clamp(SCAN_EVERY, SURVEY_AT_MOST_EVERY)
        } else {
            SCAN_EVERY
        };
        !self.panes.is_empty()
    }

    fn resync(&mut self, now: Instant) {
        for watch in self.panes.values_mut() {
            watch.seen = None;
            watch.due = now;
        }
    }

    fn read_due(
        &mut self,
        multiplexer: &impl Multiplexer,
        now: Instant,
        on_request: &impl Fn(Request),
    ) {
        let mut moved = false;
        for (pane, watch) in &mut self.panes {
            if watch.due > now {
                continue;
            }
            let request = multiplexer
                .screen(pane)
                .as_deref()
                .and_then(capture::statusline)
                .map(|(name, line)| Request {
                    file: watch.cwd.join(name),
                    line,
                    editor: Some("hx"),
                });
            match request {
                Some(request) if watch.seen.as_ref() != Some(&request) => {
                    watch.seen = Some(request.clone());
                    watch.every = CAPTURE_EVERY;
                    moved = true;
                    on_request(request);
                }
                _ => watch.every = (watch.every * 2).min(CAPTURE_AT_MOST_EVERY),
            }
            watch.due = now + watch.every;
        }
        if moved {
            self.survey_every = SCAN_EVERY;
        }
    }

    fn next_due(&self) -> Option<Instant> {
        self.panes.values().map(|watch| watch.due).min()
    }
}

fn follow_in(
    multiplexer: &impl Multiplexer,
    table: &impl ProcessTable,
    own: Option<&str>,
    helix: &mut HelixPanes,
    gate: &Gate,
    on_request: &impl Fn(Request),
) -> bool {
    if !helix.survey(multiplexer, table, own, Instant::now()) {
        return false;
    }
    let survey_at = Instant::now() + helix.survey_every;
    loop {
        let glance = gate.glance();
        let now = Instant::now();
        if glance.sync {
            gate.synced();
            helix.resync(now);
        }
        if glance.open || glance.sync {
            helix.read_due(multiplexer, now, on_request);
        }
        if glance.open && now >= survey_at {
            return true;
        }
        let until = glance
            .open
            .then(|| helix.next_due().map_or(survey_at, |due| due.min(survey_at)));
        gate.wait(glance, until);
    }
}

fn follow_layer(
    layer: &Layer,
    table: &impl ProcessTable,
    helix: &mut HelixPanes,
    gate: &Gate,
    on_request: &impl Fn(Request),
) -> bool {
    let env = ProcessEnvironment;
    let own = layer.own_pane.as_deref();
    match (
        layer.kind,
        layer.control.as_deref(),
        layer.session.as_deref(),
    ) {
        (MultiplexerKind::Tmux, Some(socket), _) => {
            let tmux = Tmux::new(socket.to_path_buf(), own.map(str::to_owned));
            follow_in(&tmux, table, own, helix, gate, on_request)
        }
        (MultiplexerKind::Herdr, Some(socket), _) => {
            let program = env
                .var("HERDR_BIN_PATH")
                .unwrap_or_else(|| "herdr".to_owned());
            let herdr = Herdr::new(PathBuf::from(program), socket.to_path_buf());
            follow_in(&herdr, table, own, helix, gate, on_request)
        }
        (MultiplexerKind::Zellij, _, Some(session)) => Zellij::connect(&SystemCli, table, session)
            .is_ok_and(|zellij| follow_in(&zellij, table, own, helix, gate, on_request)),
        (MultiplexerKind::Screen, _, Some(session)) => {
            let screen = Screen::new(&SystemCli, table, session);
            follow_in(&screen, table, own, helix, gate, on_request)
        }
        (MultiplexerKind::Kitty, Some(control), _) => {
            let kitty = Kitty::new(&SystemCli, control);
            follow_in(&kitty, table, own, helix, gate, on_request)
        }
        (MultiplexerKind::Wezterm, _, _) => {
            let wezterm = Wezterm::new(&SystemCli, env.var("WEZTERM_EXECUTABLE_DIR"));
            follow_in(&wezterm, table, own, helix, gate, on_request)
        }
        (MultiplexerKind::Rex, _, _) => {
            let rex = Rex::new(&SystemCli, env.var("REX_BIN_DIR"));
            follow_in(&rex, table, own, helix, gate, on_request)
        }
        _ => false,
    }
}

fn follow_helix(gate: Gate, on_request: impl Fn(Request) + Send + 'static) {
    thread::spawn(move || {
        let mut helix = HelixPanes::default();
        loop {
            let glance = gate.glance();
            if !glance.open && !glance.sync {
                gate.wait(glance, None);
                continue;
            }
            let followed = system_processes().is_ok_and(|table| {
                detect(
                    &ProcessEnvironment,
                    &ancestors(&table, Pid(std::process::id())),
                )
                .iter()
                .any(|layer| follow_layer(layer, &table, &mut helix, &gate, &on_request))
            });
            if !followed {
                helix.panes.clear();
                gate.synced();
                let glance = gate.glance();
                gate.wait(glance, Some(Instant::now() + SCAN_EVERY));
            }
        }
    });
}

pub fn follow_editors(
    pdf: Arc<Mutex<PathBuf>>,
    gate: Gate,
    on_request: impl Fn(Request) + Send + Sync + 'static,
) {
    let on_request = Arc::new(on_request);
    let helix = Arc::clone(&on_request);
    follow_neovims(pdf, move |request| on_request(request));
    follow_helix(gate, move |request| helix(request));
}

#[derive(Default)]
pub struct Jumper {
    tmux: Option<(PathBuf, Option<String>, Tmux)>,
}

impl Jumper {
    fn tmux(&mut self, socket: &Path, own: Option<&str>) -> &Tmux {
        let reusable = self
            .tmux
            .as_ref()
            .is_some_and(|(held, held_own, _)| held == socket && held_own.as_deref() == own);
        if !reusable {
            self.tmux = Some((
                socket.to_path_buf(),
                own.map(str::to_owned),
                Tmux::new(socket.to_path_buf(), own.map(str::to_owned)),
            ));
        }
        let (_, _, tmux) = self.tmux.as_ref().expect("the tmux adapter was just set");
        tmux
    }

    fn jump_at(&mut self, at: &SourceLocation, inputs: &[PathBuf]) -> Jumped {
        let env = ProcessEnvironment;
        let Ok(table) = system_processes() else {
            return Jumped::NotChosen(Choice::NoEditor);
        };
        let layers = detect(&env, &ancestors(&table, Pid(std::process::id())));
        let loaded = OnDisk::new(&table, &env);
        let wanted = Wanted { at, inputs };
        let rpc = Socket;
        let mut unavailable = None;
        for layer in layers.iter().map(Some).chain([None]) {
            let own = layer.and_then(|layer| layer.own_pane.as_deref());
            let placed = layer.map(|layer| {
                (
                    layer.kind,
                    layer.control.as_deref(),
                    layer.session.as_deref(),
                )
            });
            let jumped = match placed {
                Some((MultiplexerKind::Tmux, Some(socket), _)) => {
                    jump_with(self.tmux(socket, own), &table, own, wanted, &loaded, &rpc)
                }
                Some((MultiplexerKind::Herdr, Some(socket), _)) => {
                    let program = env
                        .var("HERDR_BIN_PATH")
                        .unwrap_or_else(|| "herdr".to_owned());
                    let herdr = Herdr::new(PathBuf::from(program), socket.to_path_buf());
                    jump_with(&herdr, &table, own, wanted, &loaded, &rpc)
                }
                Some((MultiplexerKind::Zellij, _, Some(session))) => {
                    match Zellij::connect(&SystemCli, &table, session) {
                        Ok(zellij) => jump_with(&zellij, &table, own, wanted, &loaded, &rpc),
                        Err(missing) => {
                            unavailable.get_or_insert(Jumped::Unavailable(missing.to_string()));
                            continue;
                        }
                    }
                }
                Some((MultiplexerKind::Screen, _, Some(session))) => {
                    let screen = Screen::new(&SystemCli, &table, session);
                    jump_with(&screen, &table, own, wanted, &loaded, &rpc)
                }
                Some((MultiplexerKind::Kitty, Some(control), _)) => {
                    let kitty = Kitty::new(&SystemCli, control);
                    jump_with(&kitty, &table, own, wanted, &loaded, &rpc)
                }
                Some((MultiplexerKind::Wezterm, _, _)) => {
                    let wezterm = Wezterm::new(&SystemCli, env.var("WEZTERM_EXECUTABLE_DIR"));
                    jump_with(&wezterm, &table, own, wanted, &loaded, &rpc)
                }
                Some((MultiplexerKind::Rex, _, _)) => {
                    let rex = Rex::new(&SystemCli, env.var("REX_BIN_DIR"));
                    jump_with(&rex, &table, own, wanted, &loaded, &rpc)
                }
                Some(_) => {
                    if let Some(hint) = layer.and_then(|layer| layer.hint()) {
                        unavailable.get_or_insert(Jumped::Unavailable(hint.to_owned()));
                    }
                    continue;
                }
                None => jump_plain(&table, wanted, &loaded, &rpc),
            };
            if !matches!(jumped, Jumped::NotChosen(Choice::NoEditor)) {
                return jumped;
            }
        }
        unavailable.unwrap_or(Jumped::NotChosen(Choice::NoEditor))
    }
}

impl Editors for Jumper {
    fn jump(&mut self, at: &SourceLocation, inputs: &[PathBuf], place: &str) -> String {
        self.jump_at(at, inputs).status(place)
    }
}

#[cfg(test)]
mod tests {
    use super::process::Pid;
    use super::*;

    use std::cell::RefCell;

    use super::inject::fake::Recorder;
    use super::probe::fake::{FakeMultiplexer, layout};
    use super::probe::{Editor, Pane};
    use super::process::fake::{FakeTable, OUR_UID};

    struct Nvim {
        answer: fn() -> Result<(), RpcError>,
        calls: RefCell<Vec<(PathBuf, PathBuf, u32)>>,
    }

    impl Nvim {
        fn answering(answer: fn() -> Result<(), RpcError>) -> Self {
            Self {
                answer,
                calls: RefCell::new(Vec::new()),
            }
        }

        fn unreachable() -> Self {
            Self::answering(|| Err(RpcError::Unreachable(anyhow::anyhow!("no socket"))))
        }

        fn blocked() -> Self {
            Self::answering(|| Err(RpcError::Failed(Failure::Refused(Refusal::Blocked))))
        }

        fn sockets(&self) -> Vec<PathBuf> {
            self.calls
                .borrow()
                .iter()
                .map(|call| call.0.clone())
                .collect()
        }
    }

    impl Rpc for Nvim {
        fn jump(&self, socket: &Path, file: &Path, line: u32) -> Result<(), RpcError> {
            self.calls
                .borrow_mut()
                .push((socket.to_path_buf(), file.to_path_buf(), line));
            (self.answer)()
        }
    }

    struct Holds(Vec<(u32, &'static str)>);

    impl LoadedFiles for Holds {
        fn holds(&self, editor: &Editor, file: &Path) -> bool {
            self.0
                .iter()
                .any(|(pid, held)| editor.identity.pid == Pid(*pid) && file == Path::new(held))
        }
    }

    fn ch5(line: u32) -> SourceLocation {
        SourceLocation {
            file: PathBuf::from("/tmp/thesis/ch5.tex"),
            line,
        }
    }

    fn jump_in_layout(
        at: &SourceLocation,
        holds: &Holds,
        screens: &[(&str, &str)],
        keep: impl Fn(&Pane) -> bool,
        rpc: &Nvim,
    ) -> (String, Recorder) {
        let (table, mut multiplexer) = layout();
        multiplexer.panes.borrow_mut().retain(|pane| keep(pane));
        for (pane, screen) in screens {
            multiplexer
                .screens
                .insert((*pane).to_owned(), (*screen).to_owned());
        }
        let recorder = Recorder::new(multiplexer);
        let jumped = jump_with(
            &recorder,
            &table,
            Some("%0"),
            Wanted { at, inputs: &[] },
            holds,
            rpc,
        );
        (jumped.status("ch5.tex:77"), recorder)
    }

    #[test]
    fn the_editor_holding_the_file_takes_the_jump_and_says_so() {
        let (status, recorder) = jump_in_layout(
            &ch5(77),
            &Holds(vec![(201, "/tmp/thesis/ch5.tex")]),
            &[],
            |_| true,
            &Nvim::unreachable(),
        );
        assert_eq!(status, "→ nvim in tmux %1 · ch5.tex:77");
        assert_eq!(
            recorder.sent_to("%1"),
            vec![b"\x1c\x0e:drop /tmp/thesis/ch5.tex | 77\r".to_vec()]
        );
        assert_eq!(recorder.sent.borrow().len(), 1);
    }

    #[test]
    fn a_neovim_with_a_socket_is_jumped_over_rpc_and_nothing_is_typed() {
        let nvim = Nvim::answering(|| Ok(()));
        let (status, recorder) = jump_in_layout(
            &ch5(77),
            &Holds(vec![(201, "/tmp/thesis/ch5.tex")]),
            &[],
            |_| true,
            &nvim,
        );
        assert_eq!(status, "→ nvim in tmux %1 · ch5.tex:77");
        assert!(recorder.sent.borrow().is_empty());
        assert_eq!(
            *nvim.calls.borrow(),
            [(
                PathBuf::from("/run/user/1000/nvim.202.0"),
                PathBuf::from("/tmp/thesis/ch5.tex"),
                77
            )]
        );
    }

    #[test]
    fn a_neovim_refusing_over_rpc_gets_nothing_typed_either() {
        let (status, recorder) = jump_in_layout(
            &ch5(77),
            &Holds(vec![(201, "/tmp/thesis/ch5.tex")]),
            &[],
            |_| true,
            &Nvim::blocked(),
        );
        assert_eq!(
            status,
            "ch5.tex:77 · nvim in tmux %1 refused: waiting at a prompt"
        );
        assert!(recorder.sent.borrow().is_empty());
    }

    fn terminals() -> FakeTable {
        let mut table = FakeTable::default();
        table
            .spawn(201, 1, "nvim")
            .foreground(201, 201)
            .spawn(202, 201, "nvim")
            .listens(202, "/run/user/1000/nvim.202.0")
            .spawn(301, 1, "nvim")
            .foreground(301, 301)
            .listens(301, "/tmp/n.sock")
            .spawn(400, 1, "nvim")
            .foreground(400, 400)
            .owned_by(400, OUR_UID + 1)
            .listens(400, "/tmp/theirs.sock")
            .spawn(500, 1, "vim")
            .foreground(500, 500)
            .listens(500, "/tmp/vim.sock")
            .spawn(600, 1, "nvim")
            .foreground(600, 600);
        table
    }

    fn jump_in_terminals(holds: &Holds, rpc: &Nvim) -> String {
        let main = PathBuf::from("/tmp/thesis/main.tex");
        jump_plain(
            &terminals(),
            Wanted {
                at: &ch5(77),
                inputs: &[main],
            },
            holds,
            rpc,
        )
        .status("ch5.tex:77")
    }

    #[test]
    fn plain_terminal_neovims_must_be_ours_have_a_socket_and_hold_an_input() {
        let nvim = Nvim::answering(|| Ok(()));
        let everyone = [201, 301, 400, 500, 600].map(|pid| (pid, "/tmp/elsewhere.tex"));
        let strangers = [400, 500, 600].map(|pid| (pid, "/tmp/thesis/ch5.tex"));
        for holds in [everyone.to_vec(), strangers.to_vec()] {
            let status = jump_in_terminals(&Holds(holds), &nvim);
            assert_eq!(status, "ch5.tex:77 · no editor found");
        }
        assert!(nvim.calls.borrow().is_empty());
    }

    #[test]
    fn the_plain_neovim_holding_the_file_wins_over_one_holding_another_input() {
        let nvim = Nvim::answering(|| Ok(()));
        let holds = Holds(vec![
            (301, "/tmp/thesis/main.tex"),
            (201, "/tmp/thesis/ch5.tex"),
        ]);
        assert_eq!(
            jump_in_terminals(&holds, &nvim),
            "→ nvim (rpc) · ch5.tex:77"
        );
        assert_eq!(
            *nvim.calls.borrow(),
            [(
                PathBuf::from("/run/user/1000/nvim.202.0"),
                PathBuf::from("/tmp/thesis/ch5.tex"),
                77
            )]
        );
    }

    #[test]
    fn two_plain_neovims_holding_inputs_tie_and_neither_is_jumped() {
        let nvim = Nvim::answering(|| Ok(()));
        let holds = Holds(vec![
            (201, "/tmp/thesis/main.tex"),
            (301, "/tmp/thesis/main.tex"),
        ]);
        assert_eq!(
            jump_in_terminals(&holds, &nvim),
            "2 editors could take ch5.tex:77"
        );
        assert!(nvim.calls.borrow().is_empty());
    }

    #[test]
    fn only_our_neovims_holding_an_input_of_the_pdf_are_followed() {
        let holds = Holds(vec![
            (201, "/tmp/thesis/main.tex"),
            (301, "/tmp/elsewhere.tex"),
            (400, "/tmp/thesis/main.tex"),
            (500, "/tmp/thesis/main.tex"),
            (600, "/tmp/thesis/main.tex"),
        ]);
        let inputs = [PathBuf::from("/tmp/thesis/main.tex")];
        assert_eq!(
            neovims_holding(&terminals(), &holds, &inputs),
            [PathBuf::from("/run/user/1000/nvim.202.0")]
        );
    }

    #[test]
    fn a_neovim_is_watched_once_and_its_cursor_is_named_until_it_hangs_up() {
        use std::io::Write;
        let socket =
            std::env::temp_dir().join(format!("termleaf-watch-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let watched = Watched::default();
        let (sent, received) = std::sync::mpsc::channel();
        let on_request = Arc::new(move |request: Request| {
            let _ = sent.send(request);
        });
        watch(socket.clone(), &watched, &on_request);
        watch(socket.clone(), &watched, &on_request);
        let (mut stream, _) = listener.accept().unwrap();
        let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
        for (id, result) in [(1, &[0x92, 0x07, 0x80][..]), (2, &[0xc0])] {
            nvim::decode(&mut reader, 0).unwrap();
            stream.write_all(&[0x94, 0x01, id, 0xc0]).unwrap();
            stream.write_all(result).unwrap();
        }
        let mut notice = vec![0x93, 0x02];
        nvim::encode(&nvim::Arg::Text("termleaf_cursor"), &mut notice);
        notice.push(0x92);
        nvim::encode(&nvim::Arg::Text("/tmp/thesis/ch5.tex"), &mut notice);
        notice.push(0x0c);
        stream.write_all(&notice).unwrap();
        assert_eq!(
            received.recv_timeout(Duration::from_secs(5)),
            Ok(Request {
                file: PathBuf::from("/tmp/thesis/ch5.tex"),
                line: 12,
                editor: Some("nvim"),
            })
        );
        drop((stream, reader));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while watched.lock().unwrap().contains(&socket) {
            assert!(std::time::Instant::now() < deadline, "still watched");
            thread::sleep(Duration::from_millis(10));
        }
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err());
        std::fs::remove_file(&socket).unwrap();
    }

    #[test]
    fn a_helix_pane_is_read_once_due_and_backs_off_while_it_stays_still() {
        let (mut table, mut multiplexer) = layout();
        let requests = RefCell::new(Vec::new());
        let push = |request: Request| requests.borrow_mut().push(request);
        let at = |line| Request {
            file: PathBuf::from("/tmp/thesis/chapters/ch5.tex"),
            line,
            editor: Some("hx"),
        };
        let show = |multiplexer: &mut FakeMultiplexer, screen: &str| {
            multiplexer
                .screens
                .insert("%3".to_owned(), screen.to_owned());
        };
        let start = Instant::now();
        let after = |millis| start + Duration::from_millis(millis);
        let mut helix = HelixPanes::default();
        show(&mut multiplexer, " NOR   chapters/ch5.tex   1 sel  40:1\n");
        assert!(!helix.survey(&multiplexer, &table, Some("%0"), start));
        table.argv(401, &["hx"], "/tmp/thesis");
        assert!(helix.survey(&multiplexer, &table, Some("%0"), start));
        let read = |helix: &mut HelixPanes, multiplexer: &FakeMultiplexer, millis| {
            helix.read_due(multiplexer, after(millis), &push);
            helix.panes["%3"].every.as_millis()
        };
        assert_eq!(read(&mut helix, &multiplexer, 0), 500);
        assert_eq!(read(&mut helix, &multiplexer, 400), 500);
        assert_eq!(read(&mut helix, &multiplexer, 500), 1000);
        show(&mut multiplexer, "typable-command\n:o\n");
        assert_eq!(read(&mut helix, &multiplexer, 1500), 2000);
        assert_eq!(read(&mut helix, &multiplexer, 3500), 2000);
        assert_eq!(helix.next_due(), Some(after(5500)));
        for survey_every in [4, 8, 8] {
            assert!(helix.survey(&multiplexer, &table, Some("%0"), start));
            assert_eq!(helix.survey_every, Duration::from_secs(survey_every));
        }
        show(
            &mut multiplexer,
            " INS   chapters/ch5.tex [+]   1 sel  41:3\n",
        );
        assert_eq!(read(&mut helix, &multiplexer, 5500), 500);
        assert_eq!(helix.survey_every, SCAN_EVERY);
        helix.resync(after(5600));
        assert_eq!(read(&mut helix, &multiplexer, 5600), 500);
        assert_eq!(*requests.borrow(), [at(40), at(41), at(41)]);
        multiplexer.panes.replace(Vec::new());
        assert!(!helix.survey(&multiplexer, &table, Some("%0"), start));
        assert!(!helix.survey(&multiplexer, &table, Some("%0"), start));
        assert!(helix.panes.is_empty());
        assert_eq!(helix.survey_every, SCAN_EVERY);
    }

    #[test]
    fn a_multiplexer_that_cannot_be_reached_follows_nothing() {
        let missing = Some(PathBuf::from("/nonexistent/termleaf-follow"));
        let layer = |kind, control: Option<PathBuf>, session: Option<&str>| Layer {
            kind,
            own_pane: None,
            session: session.map(str::to_owned),
            control,
        };
        let requests = RefCell::new(Vec::new());
        let mut helix = HelixPanes::default();
        for unreachable in [
            layer(MultiplexerKind::Tmux, missing.clone(), None),
            layer(MultiplexerKind::Herdr, missing.clone(), None),
            layer(MultiplexerKind::Zellij, None, Some("termleaf-none")),
            layer(MultiplexerKind::Screen, None, Some("termleaf-none")),
            layer(MultiplexerKind::Kitty, missing.clone(), None),
            layer(MultiplexerKind::Konsole, None, None),
        ] {
            assert!(!follow_layer(
                &unreachable,
                &FakeTable::default(),
                &mut helix,
                &Gate::default(),
                &|request| requests.borrow_mut().push(request),
            ));
        }
        assert!(requests.borrow().is_empty());
    }

    #[test]
    fn a_plain_neovim_that_refuses_or_cannot_be_reached_is_reported() {
        let holds = Holds(vec![(301, "/tmp/thesis/main.tex")]);
        let blocked = Nvim::blocked();
        assert_eq!(
            jump_in_terminals(&holds, &blocked),
            "ch5.tex:77 · nvim (rpc) refused: waiting at a prompt"
        );
        assert_eq!(blocked.sockets(), [PathBuf::from("/tmp/n.sock")]);
        assert_eq!(
            jump_in_terminals(&holds, &Nvim::unreachable()),
            "ch5.tex:77 · nvim (rpc) could not send: no socket"
        );
    }

    #[test]
    fn a_shell_pane_alone_gets_nothing_and_no_editor_is_found() {
        let (status, recorder) = jump_in_layout(
            &ch5(77),
            &Holds(Vec::new()),
            &[],
            |pane| pane.id == "%0" || pane.id == "%4",
            &Nvim::unreachable(),
        );
        assert_eq!(status, "ch5.tex:77 · no editor found");
        assert!(recorder.sent.borrow().is_empty());
    }

    #[test]
    fn a_multiplexer_that_cannot_be_used_is_named_when_nothing_jumps() {
        let jumped = Jumped::Unavailable("zellij 0.44+ needed (found 0.43.1)".to_owned());
        assert_eq!(
            jumped.status("ch5.tex:77"),
            "ch5.tex:77 · zellij 0.44+ needed (found 0.43.1)"
        );
    }

    #[test]
    fn a_path_the_editor_would_run_needs_rpc() {
        let at = SourceLocation {
            file: PathBuf::from("/tmp/a|b/ch5.tex"),
            line: 77,
        };
        let (status, recorder) = jump_in_layout(
            &at,
            &Holds(vec![(201, "/tmp/a|b/ch5.tex")]),
            &[],
            |_| true,
            &Nvim::unreachable(),
        );
        assert_eq!(status, "ch5.tex:77 · path needs RPC");
        assert!(recorder.sent.borrow().is_empty());
    }

    #[test]
    fn a_blocking_prompt_is_named_with_the_editor_it_stopped() {
        let (status, recorder) = jump_in_layout(
            &ch5(77),
            &Holds(vec![(301, "/tmp/thesis/ch5.tex")]),
            &[("%2", "~\nPress ENTER or type command to continue\n")],
            |_| true,
            &Nvim::unreachable(),
        );
        assert_eq!(
            status,
            "ch5.tex:77 · vim in tmux %2 refused: Press ENTER prompt"
        );
        assert!(recorder.sent.borrow().is_empty());
    }

    #[test]
    fn the_system_process_table_knows_our_own_process() {
        let table = system_processes().expect("the process table");
        let us = table
            .process(Pid(std::process::id()))
            .expect("our own process");
        assert_eq!(table.own_uid(), Some(us.uid));
    }
}
