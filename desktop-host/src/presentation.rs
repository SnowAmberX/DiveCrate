use unicode_segmentation::UnicodeSegmentation;

pub fn single_line(source: &str) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in source.chars() {
        if c.is_whitespace() || c.is_control() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    out
}

pub fn display_text(source: &str, limit: usize) -> String {
    let clean = single_line(source);
    let byte_limit = limit.saturating_mul(16);
    for (idx, (offset, grapheme)) in clean.grapheme_indices(true).enumerate() {
        // Keep entire graphemes and bound unusually long combining sequences.
        if idx == limit || offset + grapheme.len() > byte_limit {
            return format!("{}…", clean[..offset].trim_end());
        }
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn displays_multiline_titles_and_descriptions_without_changing_the_scan() {
        let title = "  星图\r\n \t 坐标\u{3000}预览  ";
        let description = (1..=40)
            .map(|i| format!("说明{i}\u{2003}\t 内容"))
            .collect::<Vec<_>>()
            .join("\r\n");
        let scan = json!({
            "name":title,
            "description":description,
            "options":[{}],
            "summary":{"files":2}
        });
        let name = display_text(scan["name"].as_str().unwrap(), 70);
        let message = display_text(scan["description"].as_str().unwrap(), 120);
        assert_eq!(name, "星图 坐标 预览");
        assert!(message.starts_with("说明1 内容 说明2 内容"));
        assert!(!message.contains(['\r', '\n', '\t', '\u{2003}']));
        assert!(message.ends_with('…'));
        assert!(message.graphemes(true).count() <= 121);
        assert_eq!(scan["name"], title);
        assert_eq!(scan["description"], description);
    }

    #[test]
    fn bounds_long_unbroken_text_and_preserves_unicode_clusters() {
        assert_eq!(
            display_text(&"大段中文".repeat(200), 8),
            "大段中文大段中文…"
        );
        assert_eq!(
            display_text(&"A".repeat(400), 70),
            format!("{}…", "A".repeat(70))
        );
        assert_eq!(display_text("á e\u{301}👩‍🚀🚀", 4), "á e\u{301}👩‍🚀…");
        assert_eq!(
            display_text(&format!("a{}", "\u{301}".repeat(4096)), 4),
            "…"
        );
        assert_eq!(display_text("自动保存", 4), "自动保存");
    }
}
