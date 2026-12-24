//! A tree of text component data, turned into the JSON the plugin API takes.

#[derive(Clone)]
pub enum Nbt {
    Bool(bool),
    Int(i32),
    Str(String),
    List(Vec<Nbt>),
    Compound(Vec<(&'static str, Nbt)>),
}

impl From<&str> for Nbt {
    fn from(text: &str) -> Self {
        Self::Str(text.into())
    }
}

impl From<String> for Nbt {
    fn from(text: String) -> Self {
        Self::Str(text)
    }
}

impl From<bool> for Nbt {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl Nbt {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Bool(value) => (*value).into(),
            Self::Int(value) => (*value).into(),
            Self::Str(text) => text.as_str().into(),
            Self::List(items) => items.iter().map(Self::to_json).collect(),
            Self::Compound(fields) => fields
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_json()))
                .collect(),
        }
    }

    /// Adds a field to a compound. Other values stay as they are.
    pub fn with(mut self, name: &'static str, value: Nbt) -> Self {
        if let Self::Compound(fields) = &mut self {
            fields.push((name, value));
        }
        self
    }
}
