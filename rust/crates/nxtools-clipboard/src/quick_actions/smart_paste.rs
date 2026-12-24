//! Local text results. Only the caller's explicit selection becomes a paste payload.
use super::{MAX_QUICK_ACTION_TEXT_BYTES, detect_text_quick_actions};

pub struct Choice {
    pub label: &'static str,
    pub text: String,
}

pub fn usable(text: &str) -> bool {
    text.len() <= MAX_QUICK_ACTION_TEXT_BYTES && !text.trim().is_empty() && !text.contains('\0')
}

pub fn text_choices(text: &str) -> Vec<Choice> {
    if !usable(text) {
        return Vec::new();
    }
    let mut choices: Vec<_> = detect_text_quick_actions(text)
        .into_iter()
        .filter(|value| usable(&value.transformed_text))
        .map(|value| Choice {
            label: value.label,
            text: value.transformed_text,
        })
        .collect();
    let mut offer = |label, result: String| {
        if result != text && usable(&result) && !choices.iter().any(|c| c.text == result) {
            choices.push(Choice {
                label,
                text: result,
            });
        }
    };
    if text.contains('\t') {
        offer("表格转 CSV", tabular_csv(text));
    }
    let mut cleaned = String::new();
    for line in text.split(['\r', '\n']) {
        let mut words = line.split_whitespace();
        if let Some(first) = words.next() {
            if !cleaned.is_empty() {
                cleaned.push_str("\r\n");
            }
            cleaned.push_str(first);
            for word in words {
                cleaned.push(' ');
                cleaned.push_str(word);
            }
        }
    }
    if text.contains(['\r', '\n']) {
        offer("合并为一行", cleaned.replace("\r\n", " "));
        offer("去除换行", text.replace(['\r', '\n'], ""));
    }
    if cleaned != text.replace("\r\n", "\n").replace('\n', "\r\n") {
        offer("清理空白和空行", cleaned);
    }
    choices.push(Choice {
        label: "纯文本",
        text: text.to_owned(),
    });
    choices
}

fn tabular_csv(text: &str) -> String {
    let mut csv = String::with_capacity(text.len());
    for (row, line) in text.lines().enumerate() {
        if row > 0 {
            csv.push_str("\r\n");
        }
        for (column, field) in line.split('\t').enumerate() {
            if column > 0 {
                csv.push(',');
            }
            if field.contains([',', '"', '\r']) {
                csv.push('"');
                csv.push_str(&field.replace('"', "\"\""));
                csv.push('"');
            } else {
                csv.push_str(field);
            }
        }
    }
    csv
}
