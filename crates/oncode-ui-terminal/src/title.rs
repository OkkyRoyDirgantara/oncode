//! The title a program gives its terminal (OSC 0/2), as shown on the terminal's tab.

/// `title` with every Windows program path shortened to the program's name, as VS Code shows it.
///
/// On Windows the console host titles the terminal with the full path of the shell
/// (`C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe`, or `C:\WINDOWS\system32\cmd.exe - npm run dev` while
/// cmd runs a command). It reads like a folder on drive C:, whatever folder the terminal is in; the tab shows
/// `powershell` and `cmd - npm run dev` instead.
pub fn display_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut rest = title;
    while let Some((start, end, name)) = program_path(rest) {
        out.push_str(&rest[..start]);
        out.push_str(name);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The first `X:\…\name.exe` in `text` (a `\\?\` prefix included): its byte range and `name`.
fn program_path(text: &str) -> Option<(usize, usize, &str)> {
    // ASCII lowercasing keeps every byte where it is, so offsets in `lower` are offsets in `text`.
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(found) = lower[from..].find(".exe") {
        let exe = from + found;
        let end = exe + 4;
        from = end;
        // `.exe` ends the name: `notes.exe.txt` is not a program.
        if bytes.get(end).is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'"' | b'\'')) {
            continue;
        }
        // The drive letter that starts the path: the last `X:\` before `.exe`, not inside a word.
        let Some(mut start) = (0..exe).rev().find(|&i| {
            bytes[i].is_ascii_alphabetic() && bytes.get(i + 1) == Some(&b':') && bytes.get(i + 2) == Some(&b'\\') && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        }) else {
            continue;
        };
        if start >= 4 && &bytes[start - 4..start] == br"\\?\" {
            start -= 4;
        }
        let name_start = text[..exe].rfind(['\\', '/']).map_or(start, |slash| slash + 1);
        if name_start < exe {
            return Some((start, end, &text[name_start..exe]));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_program_paths_become_program_names() {
        assert_eq!(display_title(r"C:\WINDOWS\System32\WindowsPowerShell\v1.0\powershell.exe"), "powershell");
        assert_eq!(display_title(r"C:\Program Files\PowerShell\7\pwsh.exe"), "pwsh");
        assert_eq!(display_title(r"C:\WINDOWS\system32\cmd.exe - npm  run dev"), "cmd - npm  run dev");
        assert_eq!(display_title(r"Administrator: C:\Windows\System32\cmd.exe"), "Administrator: cmd");
        assert_eq!(display_title(r"D:\tools\Node.EXE"), "Node");
        assert_eq!(display_title(r"\\?\C:\Windows\System32\cmd.exe"), "cmd");
        assert_eq!(display_title(r"C:\a\cmd.exe - C:\b\git.exe status"), "cmd - git status");
    }

    #[test]
    fn other_titles_stay_as_they_are() {
        for title in ["user@host: ~/project", "MINGW64:/d/work/app", "vim notes.exe.txt", "make.exe", r"D:\work\app", "Terminal 1", "", "über.exe ✓"] {
            assert_eq!(display_title(title), title);
        }
    }
}
