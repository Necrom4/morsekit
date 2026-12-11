use std::{collections::HashMap, sync::LazyLock};

static MORSE_TABLE: LazyLock<HashMap<&str, char>> = LazyLock::new(|| {
    HashMap::from([
        // Letters
        (".-", 'A'),
        ("-...", 'B'),
        ("-.-.", 'C'),
        ("-..", 'D'),
        (".", 'E'),
        ("..-.", 'F'),
        ("--.", 'G'),
        ("....", 'H'),
        ("..", 'I'),
        (".---", 'J'),
        ("-.-", 'K'),
        (".-..", 'L'),
        ("--", 'M'),
        ("-.", 'N'),
        ("---", 'O'),
        (".--.", 'P'),
        ("--.-", 'Q'),
        (".-.", 'R'),
        ("...", 'S'),
        ("-", 'T'),
        ("..-", 'U'),
        ("...-", 'V'),
        (".--", 'W'),
        ("-..-", 'X'),
        ("-.--", 'Y'),
        ("--..", 'Z'),
        // Figures
        ("-----", '0'),
        (".----", '1'),
        ("..---", '2'),
        ("...--", '3'),
        ("....-", '4'),
        (".....", '5'),
        ("-....", '6'),
        ("--...", '7'),
        ("---..", '8'),
        ("----.", '9'),
        // Punctuation
        (".-.-.-", '.'),
        ("--..--", ','),
        ("---...", ':'),
        ("..--..", '?'),
        (".----.", '\''),
        ("-....-", '-'),
        ("-..-.", '/'),
        ("-.--.", '('),
        ("-.--.-", ')'),
        (".-..-.", '"'),
        ("-...-", '='),
        (".-.-.", '+'),
        (".--.-.", '@'),
        ("-.-.--", '!'),
        ("-.-.-.", ';'),
        (".-...", '&'),
        // Word separator
        ("/", ' '),
    ])
});

static CHAR_TO_MORSE: LazyLock<HashMap<char, &'static str>> =
    LazyLock::new(|| MORSE_TABLE.iter().map(|(&code, &ch)| (ch, code)).collect());

pub(crate) fn decode(morse: &str) -> char {
    MORSE_TABLE.get(morse).copied().unwrap_or('_')
}

fn encode_char(c: char) -> &'static str {
    CHAR_TO_MORSE
        .get(&c.to_ascii_uppercase())
        .copied()
        .unwrap_or("_")
}

pub(crate) fn encode_text(text: &str) -> String {
    text.split('\n')
        .map(encode_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn encode_line(text: &str) -> String {
    let mut result = String::new();
    let mut in_space = false;

    for c in text.chars() {
        if c.is_whitespace() {
            if !result.is_empty() && !in_space {
                result.push_str(" /");
                in_space = true;
            }
        } else {
            if !result.is_empty() {
                result.push(' ');
            }
            result.push_str(encode_char(c));
            in_space = false;
        }
    }

    result
}

fn normalize_morse_char(c: char) -> char {
    match c {
        '·' | '•' | '∙' => '.',
        '–' | '—' | '−' | '‐' | '‑' => '-',
        other => other,
    }
}

pub(crate) fn normalize_morse_tokens(input: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut token = String::new();

    let push_word_sep = |tokens: &mut Vec<String>| {
        if !tokens.is_empty() && tokens.last().map(String::as_str) != Some("/") {
            tokens.push("/".to_string());
        }
    };

    let flush_token = |token: &mut String, tokens: &mut Vec<String>| {
        if !token.is_empty() {
            tokens.push(std::mem::take(token));
        }
    };

    for c in input.chars() {
        if matches!(c, '\n' | '\r' | '/' | '|') {
            flush_token(&mut token, &mut tokens);
            push_word_sep(&mut tokens);
        } else if c.is_whitespace() {
            flush_token(&mut token, &mut tokens);
        } else {
            token.push(normalize_morse_char(c));
        }
    }
    flush_token(&mut token, &mut tokens);
    while tokens.last().map(String::as_str) == Some("/") {
        tokens.pop();
    }
    tokens
}

pub(crate) fn decode_morse(input: &str) -> String {
    input
        .split('\n')
        .map(|line| {
            normalize_morse_tokens(line)
                .iter()
                .map(|token| decode(token))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::{decode, decode_morse, encode_char, encode_text};

    #[test]
    fn decodes_single_element_letter() {
        assert_eq!(decode("."), 'E');
    }

    #[test]
    fn decodes_multi_element_letter() {
        assert_eq!(decode(".-"), 'A');
    }

    #[test]
    fn decodes_number() {
        assert_eq!(decode("-----"), '0');
    }

    #[test]
    fn decodes_punctuation() {
        assert_eq!(decode("--..--"), ',');
    }

    #[test]
    fn incomplete_sequence_returns_placeholder() {
        assert_eq!(decode("--..-"), '_');
    }

    #[test]
    fn unknown_sequence_returns_placeholder() {
        assert_eq!(decode("......"), '_');
    }

    #[test]
    fn empty_input_returns_placeholder() {
        assert_eq!(decode(""), '_');
    }

    #[test]
    fn invalid_symbols_return_placeholder() {
        assert_eq!(decode("abc"), '_');
    }

    #[test]
    fn decodes_word_separator() {
        assert_eq!(decode("/"), ' ');
    }

    #[test]
    fn encodes_letters_case_insensitively() {
        assert_eq!(encode_char('a'), ".-");
        assert_eq!(encode_char('A'), ".-");
        assert_eq!(encode_text("sos"), "... --- ...");
        assert_eq!(encode_text("SOS"), "... --- ...");
    }

    #[test]
    fn encodes_numbers_and_punctuation() {
        assert_eq!(encode_text("123"), ".---- ..--- ...--");
        assert_eq!(encode_text("A/B"), ".- -..-. -...");
        assert_eq!(
            encode_text("Hi, world!"),
            ".... .. --..-- / .-- --- .-. .-.. -.. -.-.--"
        );
    }

    #[test]
    fn collapses_whitespace_and_handles_trailing_space() {
        assert_eq!(encode_text(""), "");
        assert_eq!(encode_text("   "), "");
        assert_eq!(encode_text("  a   b"), ".- / -...");
        assert_eq!(encode_text("hi "), ".... .. /");
        assert_eq!(encode_text("hi   "), ".... .. /");
    }

    #[test]
    fn unsupported_characters_use_placeholder() {
        assert_eq!(encode_text("a~b"), ".- _ -...");
    }

    #[test]
    fn round_trips_with_decode_morse() {
        let input = "HELLO, WORLD! 2026 A/B";
        let morse = encode_text(input);
        assert_eq!(decode_morse(&morse), input);
    }

    #[test]
    fn preserves_explicit_lines_in_translation() {
        assert_eq!(encode_text("Hi\n\nthere"), ".... ..\n\n- .... . .-. .");
        assert_eq!(decode_morse(".... ..\n\n- .... . .-. ."), "HI\n\nTHERE");
    }

    #[test]
    fn decode_morse_uses_explicit_word_separators() {
        assert_eq!(
            decode_morse(".... . .-.. .-.. --- / .-- --- .-. .-.. -.."),
            "HELLO WORLD"
        );
        assert_eq!(
            decode_morse(".... . .-.. .-.. ---   .-- --- .-. .-.. -.."),
            "HELLOWORLD"
        );
        assert_eq!(decode_morse(".-   /   -..."), "A B");
        assert_eq!(
            decode_morse(".... . .-.. .-.. --- /      .-- ---      .-. .-.. -.."),
            "HELLO WORLD"
        );
        assert_eq!(decode_morse(".- | -...   -.-.\n.-   -..."), "A BC\nAB");
        assert_eq!(decode_morse("... --- ... /"), "SOS");
    }
}
