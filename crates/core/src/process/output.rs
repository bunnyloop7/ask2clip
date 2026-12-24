use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read};

pub const RESULT_LIMIT: usize = 32 * 1024 * 1024;
pub const LOG_LIMIT: usize = 256 * 1024;
const LINE_LIMIT: usize = 64 * 1024;

pub fn read_whole(stream: impl Read) -> io::Result<Vec<u8>> {
    let mut output = Vec::new();
    stream
        .take(RESULT_LIMIT as u64 + 1)
        .read_to_end(&mut output)?;
    if output.len() > RESULT_LIMIT {
        return Err(io::Error::other("the output is too large"));
    }
    Ok(output)
}

pub fn for_each_line(stream: impl Read, mut on_line: impl FnMut(&str)) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    let mut line = Vec::new();
    while stream
        .by_ref()
        .take(LINE_LIMIT as u64)
        .read_until(b'\n', &mut line)?
        > 0
    {
        on_line(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']));
        line.clear();
    }
    Ok(())
}

pub fn read_log(stream: impl Read) -> io::Result<String> {
    let mut lines = VecDeque::new();
    let mut size = 0;
    for_each_line(stream, |line| {
        size += line.len() + 1;
        lines.push_back(line.to_owned());
        while size > LOG_LIMIT {
            size -= lines.pop_front().map_or(size, |line| line.len() + 1);
        }
    })?;
    Ok(Vec::from(lines).join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_result_up_to_the_limit() {
        let endless = || io::repeat(b'x');
        let full = read_whole(endless().take(RESULT_LIMIT as u64)).unwrap();
        assert_eq!(full.len(), RESULT_LIMIT);
        assert!(read_whole(endless()).is_err());
    }

    #[test]
    fn splits_lines() {
        let lines = |bytes: &[u8]| {
            let mut lines = Vec::new();
            for_each_line(bytes, |line| lines.push(line.to_owned())).unwrap();
            lines
        };
        let text = "하나\r\n\n二つ\nlast".as_bytes();
        assert_eq!(lines(text), ["하나", "", "二つ", "last"]);
        assert_eq!(lines(b"a\xffb\n"), ["a\u{fffd}b"]);
        let long = lines(&[b'x'; LINE_LIMIT + 1]);
        assert_eq!(long.iter().map(String::len).sum::<usize>(), LINE_LIMIT + 1);
    }

    #[test]
    fn drops_the_oldest_lines_of_a_log() {
        let text: String = (0..50_000).map(|number| format!("{number}\n")).collect();
        let log = read_log(text.as_bytes()).unwrap();
        assert!(log.len() <= LOG_LIMIT && log.len() > LOG_LIMIT - 10);
        assert!(text.trim_end().ends_with(&log));
        assert_eq!(read_log(&b"one\ntwo\n"[..]).unwrap(), "one\ntwo");
    }
}
