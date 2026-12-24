//! The 16 colours a team can pick. Name tags can only use these, so teams cannot use hex colours.

pub struct TeamColor {
    /// The name in config files and commands, as Minecraft spells it.
    pub name: &'static str,
    /// The `&` code
    pub code: char,
    /// Fills `{dye}` in item names, such as `{dye}_banner`.
    pub dye: &'static str,
}

const fn color(name: &'static str, code: char, dye: &'static str) -> TeamColor {
    TeamColor { name, code, dye }
}

pub const COLORS: [TeamColor; 16] = [
    color("white", 'f', "white"),
    color("gray", '7', "light_gray"),
    color("dark_gray", '8', "gray"),
    color("black", '0', "black"),
    color("red", 'c', "red"),
    color("dark_red", '4', "red"),
    color("gold", '6', "orange"),
    color("yellow", 'e', "yellow"),
    color("green", 'a', "lime"),
    color("dark_green", '2', "green"),
    color("aqua", 'b', "light_blue"),
    color("dark_aqua", '3', "cyan"),
    color("blue", '9', "blue"),
    color("dark_blue", '1', "blue"),
    color("light_purple", 'd', "magenta"),
    color("dark_purple", '5', "purple"),
];

pub fn find(name: &str) -> Option<&'static TeamColor> {
    COLORS.iter().find(|c| c.name.eq_ignore_ascii_case(name))
}

/// A team's colour, or white if the saved name is not one of the 16.
pub fn of(name: &str) -> &'static TeamColor {
    find(name).unwrap_or(&COLORS[0])
}

impl TeamColor {
    /// `dark_aqua` -> `Dark Aqua`
    pub fn pretty(&self) -> String {
        self.name
            .split('_')
            .map(|word| word[..1].to_ascii_uppercase() + &word[1..])
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub fn amp(&self) -> String {
        format!("&{}", self.code)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn names() {
        assert_eq!(super::of("DARK_AQUA").pretty(), "Dark Aqua");
        assert_eq!(super::of("nonsense").name, "white");
    }
}
