use super::SnapAnswer;
use super::SnapQuestion;
use super::SubqError;
use super::parse_answer;
use super::strict_schema::field;
use super::strict_schema::number;
use facet_value::Value;
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct SnapResponse {
    pub answers: BTreeMap<String, SnapAnswer>,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub latency_s: f64,
    pub cost_usd: f64,
    pub calls: usize,
    pub raw: Vec<Value>,
}

impl SnapResponse {
    #[must_use]
    pub fn noul(&self, key: &str) -> Option<f64> {
        match self.answers.get(key) {
            Some(SnapAnswer::Noul { noul }) => Some(*noul),
            _ => None,
        }
    }

    pub(super) fn usage(data: &Value) -> Result<(usize, usize), SubqError> {
        let usage = field(data, "usage").and_then(Value::as_object);
        let count = |name: &str| {
            let Some(value) = usage.and_then(|u| u.get(name)).filter(|v| !v.is_null()) else {
                return Ok(0);
            };
            number(value).ok_or_else(|| SubqError::Parse(format!("invalid Snap {name}")))
        };
        Ok((count("input_tokens")?, count("output_tokens")?))
    }

    pub(super) fn add_batch(
        &mut self,
        data: Value,
        questions: &[(&str, &SnapQuestion)],
        input_tokens: usize,
        output_tokens: usize,
    ) -> Result<(), SubqError> {
        let answers = field(&data, "answers").and_then(Value::as_object);
        for &(key, question) in questions {
            let answer = answers.and_then(|a| a.get(key)).ok_or_else(|| {
                SubqError::Parse(format!("Snap response missing answer for {key}"))
            })?;
            let answer = parse_answer(answer)?;
            if !matches!(
                (question, &answer),
                (SnapQuestion::Noul { .. }, SnapAnswer::Noul { .. })
                    | (SnapQuestion::Choice { .. }, SnapAnswer::Choice { .. })
                    | (SnapQuestion::Score { .. }, SnapAnswer::Score { .. })
            ) {
                return Err(SubqError::Parse(format!(
                    "Snap returned wrong answer type for {key}"
                )));
            }
            self.answers.insert(key.to_owned(), answer);
        }
        self.input_tokens = self
            .input_tokens
            .checked_add(input_tokens)
            .ok_or_else(|| SubqError::Parse("Snap input token total overflowed".into()))?;
        self.output_tokens = self
            .output_tokens
            .checked_add(output_tokens)
            .ok_or_else(|| SubqError::Parse("Snap output token total overflowed".into()))?;
        self.calls += 1;
        self.raw.push(data);
        Ok(())
    }
}
