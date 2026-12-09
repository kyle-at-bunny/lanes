use std::path::PathBuf;

/// What was dropped on the window: files from Explorer, or text such as the URL of an image dragged out of a browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    Paths(Vec<PathBuf>),
    Text(String),
}

/// The text to type into a terminal for a drop, matching Windows Terminal: paths space-separated and quoted when
/// needed, text as it is but without a trailing newline that would send it. None when there is nothing to type.
pub fn dropped_text(dropped: &Dropped) -> Option<String> {
    let text = match dropped {
        Dropped::Paths(paths) => dropped_paths_text(paths),
        Dropped::Text(text) => text.trim_end_matches(['\0', '\r', '\n']).to_string(),
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Text typed into a terminal for files dropped on it, matching Windows Terminal: space-separated, quoted when needed.
pub fn dropped_paths_text(paths: &[PathBuf]) -> String {
    paths.iter().map(|path| quote_if_needed(&path.to_string_lossy())).collect::<Vec<_>>().join(" ")
}

fn quote_if_needed(path: &str) -> String {
    if path.contains(char::is_whitespace) { format!("\"{path}\"") } else { path.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_are_joined_with_spaces() {
        let paths = [PathBuf::from(r"C:\shots\a.png"), PathBuf::from(r"C:\logs\b.txt")];
        assert_eq!(dropped_paths_text(&paths), r"C:\shots\a.png C:\logs\b.txt");
    }

    #[test]
    fn paths_with_spaces_are_quoted() {
        let paths = [PathBuf::from(r"C:\My Files\screen shot.png"), PathBuf::from(r"C:\x.png")];
        assert_eq!(dropped_paths_text(&paths), r#""C:\My Files\screen shot.png" C:\x.png"#);
    }

    #[test]
    fn no_paths_give_no_text() {
        assert_eq!(dropped_paths_text(&[]), "");
        assert_eq!(dropped_text(&Dropped::Paths(Vec::new())), None);
    }

    #[test]
    fn dropped_text_is_typed_as_is_without_a_trailing_newline() {
        let url = "https://example.com/images/cat.png";
        assert_eq!(dropped_text(&Dropped::Text(format!("{url}\r\n\0"))).as_deref(), Some(url));
        assert_eq!(dropped_text(&Dropped::Text("two\nlines\n".into())).as_deref(), Some("two\nlines"));
        assert_eq!(dropped_text(&Dropped::Text(" \r\n".into())), None);
        assert_eq!(dropped_text(&Dropped::Paths(vec![PathBuf::from(r"C:\a.png")])).as_deref(), Some(r"C:\a.png"));
    }
}
