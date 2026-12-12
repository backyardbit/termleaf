use std::io::{self, Write};
use std::os::fd::{AsRawFd, BorrowedFd};
use std::time::Instant;

use ratatui_image::picker::cap_parser::{Parser, QueryStdioOptions, Response};

#[derive(Clone, Copy, Debug, Default)]
pub struct Colors {
    pub background: Option<[u8; 3]>,
    pub foreground: Option<[u8; 3]>,
    pub accent: Option<[u8; 3]>,
}

fn channel(value: &str) -> Option<u8> {
    if !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let raw = u16::from_str_radix(value, 16).ok()?;
    match value.len() {
        1 => u8::try_from(raw * 17).ok(),
        2..=4 => u8::try_from(raw >> (4 * (value.len() - 2))).ok(),
        _ => None,
    }
}

impl Colors {
    fn record(&mut self, reply: &str) {
        let Some((role, value)) = reply.split_once(";rgb:") else {
            return;
        };
        let mut channels = value.split('/');
        let (Some(r), Some(g), Some(b), None) = (
            channels.next().and_then(channel),
            channels.next().and_then(channel),
            channels.next().and_then(channel),
            channels.next(),
        ) else {
            return;
        };
        let field = match role {
            "10" => &mut self.foreground,
            "11" => &mut self.background,
            "4;4" => &mut self.accent,
            _ => return,
        };
        *field = Some([r, g, b]);
    }
}

pub fn read(
    input: BorrowedFd<'_>,
    output: &mut impl Write,
    tmux: bool,
    options: QueryStdioOptions,
) -> io::Result<(Vec<Response>, Colors)> {
    let timeout = options.timeout;
    let (start, esc, end) = Parser::tmux_start_escape_end(tmux);
    write!(
        output,
        "{start}{esc}]10;?\x07{esc}]11;?\x07{esc}]4;4;?\x07{end}"
    )?;
    output.write_all(Parser::query(tmux, options).as_bytes())?;
    output.flush()?;
    let deadline = Instant::now() + timeout;
    let mut parser = Parser::new();
    let mut responses = Vec::new();
    let mut colors = Colors::default();
    let mut osc = String::new();
    let mut recording = false;
    let mut escaped = false;
    while let Some(byte) = read_byte(input, deadline)? {
        if escaped && byte == b']' {
            osc.clear();
            recording = true;
        } else if recording {
            if byte == 7 || (escaped && byte == b'\\') {
                colors.record(&osc);
                recording = false;
            } else if osc.len() >= 64 || (escaped && byte != b'\\') {
                recording = false;
            } else if byte != 27 {
                osc.push(char::from(byte));
            }
        }
        escaped = byte == 27;
        for response in parser.push(char::from(byte)) {
            if matches!(response, Response::Background(..)) {
                continue;
            }
            if response == Response::Status {
                return Ok((responses, colors));
            }
            responses.push(response);
        }
    }
    Ok((responses, colors))
}

fn read_byte(input: BorrowedFd<'_>, deadline: Instant) -> io::Result<Option<u8>> {
    loop {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        let timeout =
            libc::c_int::try_from(left.as_millis().saturating_add(1)).unwrap_or(libc::c_int::MAX);
        let mut descriptor = libc::pollfd {
            fd: input.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: descriptor is a live pollfd, its count is one, and input stays borrowed throughout the call.
        let ready = unsafe { libc::poll(&mut descriptor, 1, timeout) };
        if ready == 0 {
            return Ok(None);
        }
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        let mut byte = 0u8;
        // SAFETY: input is a borrowed descriptor and byte is a live one-byte buffer. The startup query is its only reader.
        let read =
            unsafe { libc::read(input.as_raw_fd(), std::ptr::from_mut(&mut byte).cast(), 1) };
        match read {
            1 => return Ok(Some(byte)),
            0 => return Ok(None),
            _ => {
                let error = io::Error::last_os_error();
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) {
                    continue;
                }
                return Err(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    #[test]
    fn theme_replies_keep_their_roles_and_leave_the_next_key_alone() {
        let (mut terminal, mut input) = UnixStream::pair().unwrap();
        terminal.write_all(b"\x1b]4;4;rgb:7a/a2/f7\x1b\\\x1b]11;rgb:1a1a/1b1b/2626\x07\x1b]10;rgb:c0c/cac/f5f\x07\x1b_Gi=31;OK\x1b\\\x1b[0nj").unwrap();
        let mut query = Vec::new();
        let (replies, colors) = read(
            input.as_fd(),
            &mut query,
            false,
            QueryStdioOptions::default(),
        )
        .unwrap();
        assert_eq!(colors.background, Some([26, 27, 38]));
        assert_eq!(colors.foreground, Some([192, 202, 245]));
        assert_eq!(colors.accent, Some([122, 162, 247]));
        assert!(replies.contains(&Response::Kitty));
        assert!(String::from_utf8(query).unwrap().contains("]11;?"));
        let mut key = [0];
        input.read_exact(&mut key).unwrap();
        assert_eq!(&key, b"j");
    }

    #[test]
    fn theme_replies_do_not_interfere_with_sixel_or_cell_size_detection() {
        for reply in [
            b"\x1b]10;rgb:ffff/ffff/ffff\x07\x1b]11;rgb:2424/2424/2424\x07\x1b]4;4;rgb:0000/0000/eeee\x07\x1b[?62;4;22;28c\x1b[6;18;9t\x1b[0nj".as_slice(),
            b"\x1b]10;rgb:ffff/ffff/ffff\x1b\\\x1b]11;rgb:2424/2424/2424\x1b\\\x1b]4;4;rgb:0000/0000/eeee\x1b\\\x1b[?62;4;22;28c\x1b[6;18;9t\x1b[0nj".as_slice(),
        ] {
            let (mut terminal, mut input) = UnixStream::pair().unwrap();
            terminal.write_all(reply).unwrap();
            let (replies, colors) = read(
                input.as_fd(),
                &mut Vec::new(),
                false,
                QueryStdioOptions::default(),
            )
            .unwrap();
            assert!(replies.contains(&Response::Sixel));
            assert!(replies.contains(&Response::CellSize(Some((9, 18)))));
            assert_eq!(colors.background, Some([36, 36, 36]));
            let mut key = [0];
            input.read_exact(&mut key).unwrap();
            assert_eq!(&key, b"j");
        }
    }

    #[test]
    fn an_unanswered_query_leaves_the_next_key_for_the_input_loop() {
        let (mut terminal, mut input) = UnixStream::pair().unwrap();
        let (replies, _) = read(
            input.as_fd(),
            &mut Vec::new(),
            false,
            QueryStdioOptions {
                timeout: Duration::from_millis(10),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(replies.is_empty());
        terminal.write_all(b"F").unwrap();
        input
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut key = [0];
        input.read_exact(&mut key).unwrap();
        assert_eq!(&key, b"F");
    }

    #[test]
    fn a_successful_query_keeps_capabilities_and_the_key_after_its_last_reply() {
        let (mut terminal, mut input) = UnixStream::pair().unwrap();
        terminal
            .write_all(b"\x1b_Gi=31;OK\x1b\\\x1b_Gi=32;OK\x1b\\\x1b[6;20;10t\x1b[0nF")
            .unwrap();
        let (replies, _) = read(
            input.as_fd(),
            &mut Vec::new(),
            false,
            QueryStdioOptions::default(),
        )
        .unwrap();
        assert!(replies.contains(&Response::Kitty));
        assert!(replies.contains(&Response::KittyCompression));
        assert!(replies.contains(&Response::CellSize(Some((10, 20)))));
        let mut key = [0];
        input
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        input.read_exact(&mut key).unwrap();
        assert_eq!(&key, b"F");
    }

    #[test]
    fn a_partial_reply_times_out_without_a_background_reader() {
        let (mut terminal, mut input) = UnixStream::pair().unwrap();
        terminal.write_all(b"\x1b[").unwrap();
        read(
            input.as_fd(),
            &mut Vec::new(),
            false,
            QueryStdioOptions {
                timeout: Duration::from_millis(10),
                ..Default::default()
            },
        )
        .unwrap();
        terminal.write_all(b"F").unwrap();
        input
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut key = [0];
        input.read_exact(&mut key).unwrap();
        assert_eq!(&key, b"F");
    }
}
