use super::SubqError;
use super::strict_schema::string;
use facet::Facet;
use facet_value::VNumber;
use facet_value::VObject;
use facet_value::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum SnapAnswer {
    Noul {
        noul: f64,
    },
    Choice {
        choice: String,
        probabilities: BTreeMap<String, f64>,
        confidence: Option<f64>,
    },
    Score {
        score: f64,
        legend: BTreeMap<String, String>,
        probabilities: BTreeMap<String, f64>,
        confidence: Option<f64>,
    },
}

fn numeric_field(object: &VObject, name: &str) -> Result<f64, SubqError> {
    object
        .get(name)
        .and_then(Value::as_number)
        .and_then(VNumber::to_f64)
        .filter(|number| number.is_finite())
        .ok_or_else(|| SubqError::Parse(format!("expected a finite number for Snap {name}")))
}

fn optional_field<T: Facet<'static> + Default>(
    object: &VObject,
    name: &str,
) -> Result<T, SubqError> {
    match object.get(name) {
        Some(value) if !value.is_null() => facet_value::from_value(value.clone())
            .map_err(|error| SubqError::Parse(format!("invalid Snap {name}: {error}"))),
        _ => Ok(T::default()),
    }
}

/// Accept the response type tag or infer it from the answer field when omitted.
///
/// # Errors
/// Rejects malformed answers and out-of-range probabilities for true/false questions.
pub fn parse_answer(raw: &Value) -> Result<SnapAnswer, SubqError> {
    let object = raw
        .as_object()
        .ok_or_else(|| SubqError::Parse("expected a Snap answer object".into()))?;
    let kind = object.get("type").and_then(string).or_else(|| {
        ["noul", "choice", "score"]
            .into_iter()
            .find(|key| object.contains_key(key))
    });
    match kind {
        Some("noul") => {
            let noul = numeric_field(object, "noul")?;
            if !(0.0..=1.0).contains(&noul) {
                return Err(SubqError::Parse("Snap noul must be in [0, 1]".into()));
            }
            Ok(SnapAnswer::Noul { noul })
        }
        Some("choice") => Ok(SnapAnswer::Choice {
            choice: object
                .get("choice")
                .and_then(string)
                .ok_or_else(|| SubqError::Parse("expected a Snap choice string".into()))?
                .to_owned(),
            probabilities: optional_field(object, "probabilities")?,
            confidence: optional_field(object, "confidence")?,
        }),
        Some("score") => Ok(SnapAnswer::Score {
            score: numeric_field(object, "score")?,
            legend: optional_field(object, "legend")?,
            probabilities: optional_field(object, "probabilities")?,
            confidence: optional_field(object, "confidence")?,
        }),
        _ => Err(SubqError::Parse("unrecognised Snap answer type".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use facet_value::value;

    #[test]
    fn invalid_answers_are_rejected() {
        for raw in [
            value!({}),
            value!({"type":"score","choice":"a"}),
            value!({"noul":(-0.01)}),
            value!({"noul":1.01}),
            value!({"noul":"yes"}),
            value!({"score":1,"legend":[]}),
        ] {
            assert!(matches!(parse_answer(&raw), Err(SubqError::Parse(_))));
        }
        let with_nulls = parse_answer(&value!({
            "type": "score",
            "score": 2.0,
            "legend": null,
            "probabilities": null,
            "confidence": null
        }))
        .expect("null optional fields should default");
        assert!(matches!(
            with_nulls,
            SnapAnswer::Score {
                score,
                legend,
                probabilities,
                confidence: None
            } if (score - 2.0).abs() < f64::EPSILON && legend.is_empty() && probabilities.is_empty()
        ));
    }
}
