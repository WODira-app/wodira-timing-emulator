/// Splits one line of delimited text, honouring RFC 4180 style double quotes
/// (`"a;b"` is one field, `""` inside quotes is a literal quote).
pub fn split_delimited(line: &str, separator: char) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if in_quotes && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' if in_quotes => in_quotes = false,
            '"' if current.is_empty() => in_quotes = true,
            c if c == separator && !in_quotes => fields.push(std::mem::take(&mut current)),
            c => current.push(c),
        }
    }
    fields.push(current);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_plain_and_quoted_fields() {
        assert_eq!(split_delimited("a;b;;c", ';'), vec!["a", "b", "", "c"]);
        assert_eq!(split_delimited(r#""x,y",2,"say ""hi""""#, ','), vec!["x,y", "2", r#"say "hi""#]);
        assert_eq!(split_delimited("1\t2", '\t'), vec!["1", "2"]);
    }
}
