//! Turns formatted config text into a Minecraft text component.

use crate::{config::parse_hex, nbt::Nbt};

/// What a placeholder stands for.
#[derive(Clone)]
pub enum Value {
    /// Inserted before formatting is read.
    Text(String),
    /// A component, such as an icon or a translated name. It takes on the style around it.
    Part(Vec<(&'static str, Nbt)>),
}

pub type Values<'a> = &'a [(&'a str, Value)];

#[derive(Clone, Default, PartialEq)]
struct Style {
    color: Option<String>,
    /// In the order of `FLAGS`
    flags: [bool; 5],
}

const FLAGS: [&str; 5] = [
    "bold",
    "italic",
    "underlined",
    "strikethrough",
    "obfuscated",
];

enum Piece<'a> {
    Text(String),
    Part(&'a [(&'static str, Nbt)]),
}

pub fn render(text: &str, accent: &str, values: Values) -> Nbt {
    let mut text = text.replace("{accent}", accent);
    for (name, value) in values {
        if let Value::Text(value) = value {
            text = text.replace(&format!("{{{name}}}"), &value.replace("{accent}", accent));
        }
    }
    let extra: Vec<Nbt> = parse(&text, values)
        .into_iter()
        .map(|(piece, style)| component(piece, style))
        .collect();
    let mut fields = vec![("text", "".into())];
    if !extra.is_empty() {
        fields.push(("extra", Nbt::List(extra)));
    }
    Nbt::Compound(fields)
}

fn parse<'a>(mut rest: &str, values: Values<'a>) -> Vec<(Piece<'a>, Style)> {
    let mut runs: Vec<(Piece, Style)> = Vec::new();
    let mut style = Style::default();
    // The colours of an open gradient and the run it starts at.
    let mut gradient: Option<(Vec<(u8, u8, u8)>, usize)> = None;

    while let Some(next) = rest.chars().next() {
        if let Some((code, length)) = read_code(rest) {
            match code {
                Code::Color(color) => {
                    style = Style {
                        color: Some(color),
                        ..Style::default()
                    };
                }
                Code::Flag(flag) => style.flags[flag] = true,
                Code::Reset => style = Style::default(),
                Code::Ampersand => push(&mut runs, '&', &style),
            }
            rest = &rest[length..];
        } else if let Some((colors, length)) = read_gradient(rest) {
            gradient = Some((colors, runs.len()));
            // A new run, so the text before the gradient keeps its colour.
            runs.push((Piece::Text(String::new()), style.clone()));
            rest = &rest[length..];
        } else if let Some(after) = rest.strip_prefix("</gradient>")
            && let Some((colors, start)) = gradient.take()
        {
            let colored = spread(runs.split_off(start), &colors);
            runs.extend(colored);
            runs.push((Piece::Text(String::new()), style.clone()));
            rest = after;
        } else if let Some((part, length)) = read_part(rest, values) {
            runs.push((Piece::Part(part), style.clone()));
            rest = &rest[length..];
        } else {
            push(&mut runs, next, &style);
            rest = &rest[next.len_utf8()..];
        }
    }
    if let Some((colors, start)) = gradient {
        let colored = spread(runs.split_off(start), &colors);
        runs.extend(colored);
    }
    runs.retain(|(piece, _)| !matches!(piece, Piece::Text(text) if text.is_empty()));
    runs
}

fn push(runs: &mut Vec<(Piece, Style)>, c: char, style: &Style) {
    match runs.last_mut() {
        Some((Piece::Text(text), last)) if last == style => text.push(c),
        _ => runs.push((Piece::Text(c.into()), style.clone())),
    }
}

enum Code {
    Color(String),
    Flag(usize),
    Reset,
    Ampersand,
}

/// Reads a `&` code and its length. Anything else after `&` stays as plain text.
fn read_code(text: &str) -> Option<(Code, usize)> {
    let after = text.strip_prefix('&')?;
    if let Some(hex) = after.get(..7).filter(|hex| parse_hex(hex).is_some()) {
        return Some((Code::Color(hex.into()), 8));
    }
    let color = |name: &str| Code::Color(name.into());
    let code = match after.chars().next()?.to_ascii_lowercase() {
        '0' => color("black"),
        '1' => color("dark_blue"),
        '2' => color("dark_green"),
        '3' => color("dark_aqua"),
        '4' => color("dark_red"),
        '5' => color("dark_purple"),
        '6' => color("gold"),
        '7' => color("gray"),
        '8' => color("dark_gray"),
        '9' => color("blue"),
        'a' => color("green"),
        'b' => color("aqua"),
        'c' => color("red"),
        'd' => color("light_purple"),
        'e' => color("yellow"),
        'f' => color("white"),
        'l' => Code::Flag(0),
        'o' => Code::Flag(1),
        'n' => Code::Flag(2),
        'm' => Code::Flag(3),
        'k' => Code::Flag(4),
        'r' => Code::Reset,
        '&' => Code::Ampersand,
        _ => return None,
    };
    Some((code, 2))
}

fn read_gradient(text: &str) -> Option<(Vec<(u8, u8, u8)>, usize)> {
    let start = "<gradient:";
    let inner = text.strip_prefix(start)?;
    let end = inner.find('>')?;
    let colors: Vec<_> = inner[..end]
        .split(':')
        .map(parse_hex)
        .collect::<Option<_>>()?;
    (colors.len() >= 2).then_some((colors, start.len() + end + 1))
}

fn read_part<'a>(text: &str, values: Values<'a>) -> Option<(&'a [(&'static str, Nbt)], usize)> {
    let inner = text.strip_prefix('{')?;
    values.iter().find_map(|(name, value)| match value {
        Value::Part(part) if inner.strip_prefix(*name)?.starts_with('}') => {
            Some((part.as_slice(), name.len() + 2))
        }
        _ => None,
    })
}

/// Colours every letter on its way from the first colour to the last.
fn spread<'a>(runs: Vec<(Piece<'a>, Style)>, colors: &[(u8, u8, u8)]) -> Vec<(Piece<'a>, Style)> {
    let mut units = Vec::new();
    for (piece, style) in runs {
        match piece {
            Piece::Text(text) => {
                units.extend(text.chars().map(|c| (Piece::Text(c.into()), style.clone())));
            }
            part => units.push((part, style)),
        }
    }
    let last = units.len().saturating_sub(1).max(1) as f32;
    for (index, (_, style)) in units.iter_mut().enumerate() {
        let position = index as f32 / last * (colors.len() - 1) as f32;
        let from = (position as usize).min(colors.len() - 2);
        let (a, b, t) = (colors[from], colors[from + 1], position - from as f32);
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        let (r, g, b) = (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2));
        style.color = Some(format!("#{r:02X}{g:02X}{b:02X}"));
    }
    units
}

fn component(piece: Piece, style: Style) -> Nbt {
    let mut fields = match piece {
        Piece::Text(text) => vec![("text", text.into())],
        Piece::Part(part) => part.to_vec(),
    };
    if let Some(color) = style.color {
        fields.push(("color", color.into()));
    }
    for (name, _) in FLAGS.into_iter().zip(style.flags).filter(|(_, on)| *on) {
        fields.push((name, true.into()));
    }
    Nbt::Compound(fields)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value as Json, json};

    use super::*;

    fn parts(text: &str, values: Values) -> Json {
        render(text, "#010203", values).to_json()["extra"].clone()
    }

    #[test]
    fn codes_and_hex() {
        assert_eq!(
            parts("a&cb&lc&#A0B1C2d&r&&&z", &[]),
            json!([
                {"text": "a"},
                {"text": "b", "color": "red"},
                {"text": "c", "color": "red", "bold": true},
                {"text": "d", "color": "#A0B1C2"},
                {"text": "&&z"},
            ])
        );
        assert_eq!(
            parts("&{accent}x", &[]),
            json!([{"text": "x", "color": "#010203"}])
        );
    }

    #[test]
    fn gradients_reach_both_ends_and_stop() {
        assert_eq!(
            parts("<gradient:#000000:#0000FF>&labc</gradient>d", &[]),
            json!([
                {"text": "a", "color": "#000000", "bold": true},
                {"text": "b", "color": "#000080", "bold": true},
                {"text": "c", "color": "#0000FF", "bold": true},
                {"text": "d", "bold": true},
            ])
        );
        // Mistakes show up as text instead of breaking the message.
        assert_eq!(
            parts("<gradient:red>x", &[]),
            json!([{"text": "<gradient:red>x"}])
        );
    }

    #[test]
    fn placeholders_take_the_style_around_them() {
        let values = [
            ("biome", Value::Part(vec![("translate", "biome.x".into())])),
            ("n", Value::Text("5".into())),
        ];
        assert_eq!(
            parts("&c{biome} {n} {other}é", &values),
            json!([
                {"translate": "biome.x", "color": "red"},
                {"text": " 5 {other}é", "color": "red"},
            ])
        );
        assert_eq!(parts("&é", &[]), json!([{"text": "&é"}]));
    }
}
