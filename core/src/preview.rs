pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let first = text.lines().next().unwrap_or("");
    let split = [',', ';', '\t', '|'].into_iter().max_by_key(|c| (first.matches(*c).count(), *c == ',')).unwrap_or(',');
    split_csv(text, split)
}

pub fn split_csv(text: &str, split: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut quoted) = (vec![], vec![], String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            c if c == split && !quoted => row.push(std::mem::take(&mut cell)),
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !quoted => {}
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_keep_quotes_and_line_breaks() {
        let t = parse_csv("name;note\r\nweb;\"a; b\"\r\ndb;\"say \"\"hi\"\"\nnow\"\r\n");
        assert_eq!(t, [vec!["name", "note"], vec!["web", "a; b"], vec!["db", "say \"hi\"\nnow"]]);
        assert_eq!(parse_csv("a,b\n1,"), [vec!["a", "b"], vec!["1", ""]]);
        assert!(parse_csv("").is_empty());
    }
}
