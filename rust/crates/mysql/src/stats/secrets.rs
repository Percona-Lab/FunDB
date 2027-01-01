//! Statements as others may see them: without passwords and keys.

use super::digest::quoted;
use crate::text::is_word;

const HIDDEN: &[u8] = b"<secret>";

/// Words before texts that are no secret in statements about accounts and replication.
const HARMLESS: [&str; 19] = [
    "USER",
    "ADMIN",
    "ROLE",
    "FOR",
    "TO",
    "FROM",
    "EXISTS",
    "COMMENT",
    "ATTRIBUTE",
    "DEFINER",
    "HOST",
    "SOURCE_HOST",
    "MASTER_HOST",
    "SOURCE_USER",
    "MASTER_USER",
    "SOURCE_LOG_FILE",
    "MASTER_LOG_FILE",
    "CHANNEL",
    "WITH",
];

/// The same in the options of a server.
const OPTIONS: [&str; 8] = [
    "SERVER", "EXISTS", "WRAPPER", "HOST", "DATABASE", "USER", "OWNER", "REGION",
];

/// The beginning of a statement, at most `size` bytes, as others may see it.
pub fn shown(text: &[u8], size: usize) -> String {
    // Passwords are at the beginning.
    let start = without_secrets(&text[..text.len().min(8 * size)]);
    let mut out = start.trim().to_string();
    if out.len() > size {
        let end = (0..=size).rev().find(|&i| out.is_char_boundary(i));
        out.truncate(end.unwrap_or(0));
        out += "...";
    }
    out
}

fn has(text: &[u8], word: &[u8]) -> bool {
    text.windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word))
}

fn about_accounts(text: &[u8]) -> bool {
    has(text, b"identified") || has(text, b"password")
}

fn about_servers(text: &[u8]) -> bool {
    has(text, b"server") && has(text, b"options")
}

/// Hides the texts in statements about accounts, replication and servers that are not known to
/// be harmless, and statements within statements that are about these.
fn without_secrets(text: &[u8]) -> String {
    let first = text.split(|&c| !is_word(c)).find(|w| !w.is_empty());
    let first = first.unwrap_or_default().to_ascii_uppercase();
    let defines = matches!(
        &first[..],
        b"CREATE" | b"ALTER" | b"SET" | b"GRANT" | b"CHANGE" | b"PREPARE" | b"START"
    );
    let accounts = defines && about_accounts(text);
    let servers = about_servers(text);
    if !accounts && !servers {
        return String::from_utf8_lossy(text).into_owned();
    }
    let mut out = vec![];
    // The last word before a text, and the last sign.
    let (mut word, mut sign) = (String::new(), 0);
    let mut server = false;
    let mut i = 0;
    while i < text.len() {
        let (from, c) = (i, text[i]);
        if matches!(c, b'\'' | b'"') {
            i = quoted(text, i, true);
            let inner = &text[from..i];
            let harmless = match server {
                true => OPTIONS.contains(&&word[..]),
                false if accounts => matches!(sign, b',' | b'@') || HARMLESS.contains(&&word[..]),
                false => true,
            };
            let nested = about_accounts(inner) || about_servers(inner);
            out.extend_from_slice(if harmless && !nested { inner } else { HIDDEN });
            (word, sign) = (String::new(), 0);
            continue;
        }
        if is_word(c) {
            while i < text.len() && is_word(text[i]) {
                i += 1;
            }
            let now = String::from_utf8_lossy(&text[from..i]).to_ascii_uppercase();
            if now == "SERVER" && matches!(&word[..], "CREATE" | "ALTER" | "REPLACE") {
                server = true;
            }
            // A hash can also be a number.
            let hash = accounts && word == "AS" && now.starts_with("0X");
            out.extend_from_slice(if hash { HIDDEN } else { &text[from..i] });
            (word, sign) = (now, 0);
            continue;
        }
        i += 1;
        if !c.is_ascii_whitespace() {
            sign = c;
        }
        server &= c != b';';
        out.push(c);
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_secrets() {
        for (text, want) in [
            ("SELECT 'password'", "SELECT 'password'"),
            (
                " create user 'a'@'%' identified by 'x''y', 'b' identified with p as 'z' comment 'c'",
                "create user 'a'@'%' identified by <secret>, 'b' identified with p as <secret> comment 'c'",
            ),
            (
                "ALTER USER a IDENTIFIED WITH caching_sha2_password AS 0x2441 REPLACE \"old\"",
                "ALTER USER a IDENTIFIED WITH caching_sha2_password AS <secret> REPLACE <secret>",
            ),
            (
                "ALTER TENANT t ADMIN 'a' IDENTIFIED BY 'b' MAX_STORAGE '1G'",
                "ALTER TENANT t ADMIN 'a' IDENTIFIED BY <secret> MAX_STORAGE <secret>",
            ),
            (
                "SET PASSWORD FOR 'a'@'b' = 'c'",
                "SET PASSWORD FOR 'a'@'b' = <secret>",
            ),
            (
                "SET PASSWORD = PASSWORD('c",
                "SET PASSWORD = PASSWORD(<secret>",
            ),
            (
                "CHANGE REPLICATION SOURCE TO SOURCE_HOST='h', SOURCE_PASSWORD='p'",
                "CHANGE REPLICATION SOURCE TO SOURCE_HOST='h', SOURCE_PASSWORD=<secret>",
            ),
            (
                "PREPARE s FROM 'CREATE USER a IDENTIFIED BY ''x'''",
                "PREPARE s FROM <secret>",
            ),
            (
                "CREATE SERVER s FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h', PASSWORD 'p', KEY 'k')",
                "CREATE SERVER s FOREIGN DATA WRAPPER s3 OPTIONS (HOST 'h', PASSWORD <secret>, KEY <secret>)",
            ),
        ] {
            assert_eq!(shown(text.as_bytes(), 1024), want);
        }
        assert_eq!(shown("SELECT 'äöü'".as_bytes(), 10), "SELECT 'ä...");
    }
}
