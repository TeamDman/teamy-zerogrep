use super::SubqError;
use facet_value::VArray;
use facet_value::VObject;
use facet_value::Value;
use facet_value::value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapQuestion {
    Noul {
        instructions: String,
        when_true: String,
        when_false: String,
    },
    Choice {
        instructions: String,
        options: BTreeMap<String, String>,
    },
    Score {
        instructions: String,
        levels: Vec<String>,
    },
}

impl SnapQuestion {
    #[must_use]
    pub fn noul(
        instructions: impl Into<String>,
        when_true: impl Into<String>,
        when_false: impl Into<String>,
    ) -> Self {
        Self::Noul {
            instructions: instructions.into(),
            when_true: when_true.into(),
            when_false: when_false.into(),
        }
    }

    /// # Errors
    /// Rejects fewer than two distinct option keys.
    pub fn choice(
        instructions: impl Into<String>,
        options: BTreeMap<String, String>,
    ) -> Result<Self, SubqError> {
        let question = Self::Choice {
            instructions: instructions.into(),
            options,
        };
        question.validate()?;
        Ok(question)
    }

    /// # Errors
    /// Rejects fewer than two ordered score levels.
    pub fn score(instructions: impl Into<String>, levels: Vec<String>) -> Result<Self, SubqError> {
        let question = Self::Score {
            instructions: instructions.into(),
            levels,
        };
        question.validate()?;
        Ok(question)
    }

    pub(super) fn validate(&self) -> Result<(), SubqError> {
        match self {
            Self::Choice { options, .. } if options.len() < 2 => Err(SubqError::Config(
                "Snap choice questions need at least two options".into(),
            )),
            Self::Score { levels, .. } if levels.len() < 2 => Err(SubqError::Config(
                "Snap score questions need at least two levels".into(),
            )),
            _ => Ok(()),
        }
    }

    pub(super) fn payload(&self) -> Value {
        let (kind, instructions, criteria) = match self {
            Self::Noul {
                instructions,
                when_true,
                when_false,
            } => (
                "noul",
                instructions,
                value!({"true": (when_true), "false": (when_false)}),
            ),
            Self::Choice {
                instructions,
                options,
            } => ("choice", instructions, VObject::from_iter(options).into()),
            Self::Score {
                instructions,
                levels,
            } => ("score", instructions, VArray::from_iter(levels).into()),
        };
        value!({"type": (kind), "instructions": (instructions), "criteria": (criteria)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimum_criteria_and_wire_shapes() -> Result<(), SubqError> {
        SnapQuestion::choice("pick", BTreeMap::from([("a".into(), "one".into())])).unwrap_err();
        SnapQuestion::score("rate", vec!["one".into()]).unwrap_err();
        let options = BTreeMap::from([("a".into(), "one".into()), ("b".into(), "two".into())]);
        assert_eq!(
            SnapQuestion::choice("pick", options)?.payload(),
            value!({"type":"choice","instructions":"pick","criteria":{"a":"one","b":"two"}})
        );
        assert_eq!(
            SnapQuestion::score("rate", vec!["low".into(), "high".into()])?.payload(),
            value!({"type":"score","instructions":"rate","criteria":["low","high"]})
        );
        assert_eq!(
            SnapQuestion::noul("present", "yes", "no").payload(),
            value!({"type":"noul","instructions":"present","criteria":{"true":"yes","false":"no"}})
        );
        Ok(())
    }
}
