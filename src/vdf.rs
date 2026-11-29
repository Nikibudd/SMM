//! A small reader for Valve's KeyValues text format, as used by Steam's
//! `libraryfolders.vdf` and `appmanifest_<appid>.acf`.

/// An object: keys in file order (keys may repeat).
pub type Obj = Vec<(String, Value)>;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    Obj(Obj),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            Value::Obj(_) => None,
        }
    }

    pub fn as_obj(&self) -> Option<&Obj> {
        match self {
            Value::Obj(o) => Some(o),
            Value::Str(_) => None,
        }
    }
}

/// The first value under `key` (keys are case-insensitive in Steam's files).
pub fn get<'a>(obj: &'a Obj, key: &str) -> Option<&'a Value> {
    obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

#[derive(Debug, PartialEq)]
enum Token {
    Str(String),
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        match c {
            c if c.is_whitespace() => {
                chars.next();
            }
            '/' => {
                chars.next();
                if chars.peek() == Some(&'/') {
                    while chars.next().is_some_and(|c| c != '\n') {}
                } else {
                    return Err("unexpected '/'".into());
                }
            }
            '{' => {
                chars.next();
                tokens.push(Token::Open);
            }
            '}' => {
                chars.next();
                tokens.push(Token::Close);
            }
            '"' => {
                chars.next();
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None => return Err("unterminated string".into()),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other),
                            None => return Err("unterminated string".into()),
                        },
                        Some(other) => s.push(other),
                    }
                }
                tokens.push(Token::Str(s));
            }
            _ => {
                let mut s = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    s.push(c);
                    chars.next();
                }
                tokens.push(Token::Str(s));
            }
        }
    }
    Ok(tokens)
}

/// Parses a whole file into its top-level object.
pub fn parse(text: &str) -> Result<Obj, String> {
    let tokens = tokenize(text)?;
    let mut pos = 0;
    let obj = parse_obj(&tokens, &mut pos, false)?;
    Ok(obj)
}

fn parse_obj(tokens: &[Token], pos: &mut usize, nested: bool) -> Result<Obj, String> {
    let mut obj = Obj::new();
    loop {
        match tokens.get(*pos) {
            None if nested => return Err("missing '}'".into()),
            None => return Ok(obj),
            Some(Token::Close) if nested => {
                *pos += 1;
                return Ok(obj);
            }
            Some(Token::Close) => return Err("unexpected '}'".into()),
            Some(Token::Open) => return Err("unexpected '{'".into()),
            Some(Token::Str(key)) => {
                *pos += 1;
                let value = match tokens.get(*pos) {
                    Some(Token::Str(s)) => {
                        *pos += 1;
                        Value::Str(s.clone())
                    }
                    Some(Token::Open) => {
                        *pos += 1;
                        Value::Obj(parse_obj(tokens, pos, true)?)
                    }
                    _ => return Err(format!("missing value for \"{key}\"")),
                };
                obj.push((key.clone(), value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARIES: &str = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
		{
			"228980"		"1088837766"
			"387990"		"20597327897"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
	}
}
"#;

    #[test]
    fn parses_library_folders() {
        let root = parse(LIBRARIES).unwrap();
        let libs = get(&root, "LibraryFolders").unwrap().as_obj().unwrap();
        assert_eq!(libs.len(), 2);
        let first = libs[0].1.as_obj().unwrap();
        assert_eq!(get(first, "path").unwrap().as_str(), Some(r"C:\Program Files (x86)\Steam"));
        let apps = get(first, "apps").unwrap().as_obj().unwrap();
        assert!(get(apps, "387990").is_some());
        let second = libs[1].1.as_obj().unwrap();
        assert_eq!(get(second, "path").unwrap().as_str(), Some(r"D:\SteamLibrary"));
    }

    #[test]
    fn skips_comments_and_bare_words() {
        let root = parse("// comment\nkey value\n\"a\" { b \"c\" }").unwrap();
        assert_eq!(get(&root, "key").unwrap().as_str(), Some("value"));
        let a = get(&root, "a").unwrap().as_obj().unwrap();
        assert_eq!(get(a, "b").unwrap().as_str(), Some("c"));
    }

    #[test]
    fn rejects_broken_files() {
        assert!(parse("\"a\" {").is_err());
        assert!(parse("\"a\"").is_err());
        assert!(parse("}").is_err());
        assert!(parse("\"a").is_err());
    }
}
