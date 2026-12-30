#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ParsedQuery {
    pub scope: Scope,
    pub fts: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    All,
    Title,
    Notes,
    Tag,
    Speaker,
    Transcript,
    Marker,
}

enum QueryToken {
    Operator(&'static str),
    Term(String),
}

pub(crate) fn parse_query(input: &str) -> Option<ParsedQuery> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    let (scope, input) = match input.split_once(':') {
        Some((field, value)) => match field.to_ascii_lowercase().as_str() {
            "title" => (Scope::Title, value),
            "notes" => (Scope::Notes, value),
            "tag" => (Scope::Tag, value),
            "speaker" => (Scope::Speaker, value),
            "transcript" => (Scope::Transcript, value),
            "marker" => (Scope::Marker, value),
            _ => (Scope::All, input),
        },
        None => (Scope::All, input),
    };

    let words = tokenize(input.trim());
    if words.is_empty() {
        return None;
    }

    let last_word_index = words.len() - 1;
    let tokens = words
        .into_iter()
        .enumerate()
        .filter_map(|(index, word)| match word.as_str() {
            "AND" => Some(QueryToken::Operator("AND")),
            "OR" => Some(QueryToken::Operator("OR")),
            "NOT" => Some(QueryToken::Operator("NOT")),
            _ => {
                let is_last_bare_word = index == last_word_index
                    && !word.contains('"')
                    && word.chars().last().is_some_and(char::is_alphanumeric);
                let term = quote_word(&word, is_last_bare_word);
                (!term.is_empty()).then_some(QueryToken::Term(term))
            }
        })
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        match &tokens[index] {
            QueryToken::Operator("AND")
                if index > 0
                    && index + 2 < tokens.len()
                    && matches!(tokens[index - 1], QueryToken::Term(_))
                    && matches!(tokens[index + 1], QueryToken::Operator("NOT"))
                    && matches!(tokens[index + 2], QueryToken::Term(_)) =>
            {
                output.push("NOT".to_string());
                index += 1;
            }
            QueryToken::Operator(operator)
                if index > 0
                    && index + 1 < tokens.len()
                    && matches!(tokens[index - 1], QueryToken::Term(_))
                    && matches!(tokens[index + 1], QueryToken::Term(_)) =>
            {
                output.push((*operator).to_string());
            }
            QueryToken::Operator(operator) => {
                output.push(quote_word(operator, false));
            }
            QueryToken::Term(term) if !term.is_empty() => output.push(term.clone()),
            QueryToken::Term(_) => {}
        }
        index += 1;
    }

    if output.is_empty() {
        return None;
    }
    Some(ParsedQuery {
        scope,
        fts: output.join(" "),
    })
}

fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut in_quotes = false;
    for character in input.chars() {
        if character == '"' {
            in_quotes = !in_quotes;
            token.push(character);
        } else if character.is_whitespace() && !in_quotes {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
        } else {
            token.push(character);
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn quote_word(word: &str, prefix_bare_word: bool) -> String {
    let (word, prefix) = word
        .strip_suffix('*')
        .map_or((word, prefix_bare_word), |word| (word, true));
    let word = word.replace('"', "");
    if word.is_empty() {
        return String::new();
    }
    let suffix = if prefix { "*" } else { "" };
    format!("\"{word}\"{suffix}")
}

#[cfg(test)]
mod tests {
    use super::{ParsedQuery, Scope, parse_query};

    fn parsed_fts(input: &str) -> Option<String> {
        parse_query(input).map(|query| query.fts)
    }

    #[test]
    fn parses_words_phrases_and_prefixes() {
        assert_eq!(
            parse_query("alpha beta"),
            Some(ParsedQuery {
                scope: Scope::All,
                fts: "\"alpha\" \"beta\"*".into(),
            })
        );
        assert_eq!(parsed_fts("\"remote 1\""), Some("\"remote 1\"".into()));
        assert_eq!(parsed_fts("road*"), Some("\"road\"*".into()));
    }

    #[test]
    fn prefixes_the_last_bare_word_and_normalizes_and_not() {
        assert_eq!(parsed_fts("road"), Some("\"road\"*".into()));
        assert_eq!(parsed_fts("\"road map\""), Some("\"road map\"".into()));
        assert_eq!(parsed_fts("a AND NOT b"), Some("\"a\" NOT \"b\"*".into()));
    }

    #[test]
    fn preserves_boolean_operators_only_between_terms() {
        assert_eq!(parsed_fts("a AND b"), Some("\"a\" AND \"b\"*".into()));
        assert_eq!(parsed_fts("a OR b"), Some("\"a\" OR \"b\"*".into()));
        assert_eq!(parsed_fts("a NOT b"), Some("\"a\" NOT \"b\"*".into()));
        assert_eq!(parsed_fts("AND b"), Some("\"AND\" \"b\"*".into()));
    }

    #[test]
    fn parses_field_scopes_and_empty_queries() {
        assert_eq!(
            parse_query("speaker:alice").map(|query| query.scope),
            Some(Scope::Speaker)
        );
        assert_eq!(
            parse_query("MARKER:at risk").map(|query| query.scope),
            Some(Scope::Marker)
        );
        assert!(parse_query("speaker:").is_none());
        assert!(parse_query("  ").is_none());
    }

    #[test]
    fn quotes_fts_syntax_and_ignores_empty_prefixes() {
        assert_eq!(parsed_fts("NEAR("), Some("\"NEAR(\"".into()));
        assert_eq!(parsed_fts("a\"b"), Some("\"ab\"".into()));
        assert!(parse_query("*").is_none());
        assert!(parse_query(")").is_some());
    }
}
