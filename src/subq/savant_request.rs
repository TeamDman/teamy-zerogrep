use super::SubqError;
use super::constants::DEFAULT_MAX_TOKENS;
use super::constants::FORBIDDEN_SAVANT_PARAMS;
use super::constants::MIN_MAX_TOKENS;
use super::constants::PROMPT_CACHE_KEY_MIN_CHARS;
use super::constants::SAVANT_MAX_N;
use super::strict_schema::assert_strict_schema;
use super::strict_schema::field;
use super::strict_schema::string;
use crate::domain::ReasoningEffort;
use crate::session::Message;
use facet_value::VObject;
use facet_value::Value;
use facet_value::to_value;
use facet_value::value;
use sha2::Digest;
use sha2::Sha256;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct SavantRequest {
    pub messages: Vec<Message>,
    pub response_format: Option<Value>,
    pub reasoning_effort: ReasoningEffort,
    pub max_tokens: usize,
    pub temperature: Option<f64>,
    pub stream: bool,
    pub n: usize,
    pub target_valid: Option<usize>,
    pub deadline_s: Option<f64>,
    pub est_input_tokens: Option<usize>,
    pub prompt_cache_key: Option<String>,
    pub tag: Option<String>,
    pub extra: BTreeMap<String, Value>,
}
impl Default for SavantRequest {
    fn default() -> Self {
        Self {
            messages: vec![],
            response_format: None,
            reasoning_effort: ReasoningEffort::High,
            max_tokens: DEFAULT_MAX_TOKENS,
            temperature: None,
            stream: false,
            n: 1,
            target_valid: None,
            deadline_s: None,
            est_input_tokens: None,
            prompt_cache_key: None,
            tag: None,
            extra: BTreeMap::new(),
        }
    }
}

#[must_use]
pub fn derive_prompt_cache_key(messages: &[Message], min_chars: usize) -> Option<String> {
    let (_, prefix) = messages.split_last()?;
    if prefix.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    let mut chars = 0;
    for message in prefix {
        chars += message.content.chars().count();
        hash.update(message.role.as_bytes());
        hash.update([0x1f]);
        hash.update(message.content.as_bytes());
        hash.update([0x1e]);
    }
    (chars >= min_chars).then(|| format!("zg:{:.24}", format!("{:x}", hash.finalize())))
}

impl SavantRequest {
    pub(super) fn validate(&self) -> Result<(), SubqError> {
        if !(1..=SAVANT_MAX_N).contains(&self.n)
            || self
                .target_valid
                .is_some_and(|target| !(1..=self.n).contains(&target))
        {
            return Err(SubqError::Config(
                "expected 1 <= target_valid <= n <= 8".into(),
            ));
        }
        if !matches!(self.temperature, None | Some(1.0)) {
            return Err(SubqError::Config("temperature must be omitted or 1".into()));
        }
        if self
            .deadline_s
            .is_some_and(|s| Duration::try_from_secs_f64(s).is_err())
        {
            return Err(SubqError::Config("invalid deadline".into()));
        }
        if let Some(format) = &self.response_format
            && field(format, "type").and_then(string) == Some("json_schema")
        {
            let wrapper = field(format, "json_schema")
                .ok_or_else(|| SubqError::Config("missing json_schema".into()))?;
            if field(wrapper, "strict").and_then(Value::as_bool) != Some(true) {
                return Err(SubqError::Config("json_schema requires strict mode".into()));
            }
            assert_strict_schema(
                field(wrapper, "schema")
                    .ok_or_else(|| SubqError::Config("missing schema".into()))?,
            )?;
        }
        for key in self.extra.keys() {
            if FORBIDDEN_SAVANT_PARAMS.contains(&key.as_str())
                || matches!(
                    key.as_str(),
                    "model"
                        | "messages"
                        | "max_tokens"
                        | "reasoning_effort"
                        | "temperature"
                        | "n"
                        | "response_format"
                        | "stream"
                        | "stream_options"
                        | "prompt_cache_key"
                )
            {
                return Err(SubqError::Config(format!(
                    "forbidden or reserved Savant parameter {key}"
                )));
            }
        }
        Ok(())
    }
    pub(super) fn payload(&self, model: &str, stream: bool) -> Result<Value, SubqError> {
        self.validate()?;
        let mut payload = VObject::new();
        payload.insert("model", model);
        payload.insert(
            "messages",
            to_value(&self.messages).map_err(|e| SubqError::Config(e.to_string()))?,
        );
        payload.insert("max_tokens", self.max_tokens.max(MIN_MAX_TOKENS) as u64);
        payload.insert(
            "reasoning_effort",
            match self.reasoning_effort {
                ReasoningEffort::Low => "low",
                ReasoningEffort::High => "high",
                ReasoningEffort::Max => "max",
            },
        );
        if self.temperature.is_some() {
            payload.insert("temperature", 1);
        }
        if self.n > 1 {
            payload.insert("n", self.n as u64);
        }
        if let Some(format) = &self.response_format {
            payload.insert("response_format", format.clone());
        }
        if stream {
            payload.insert("stream", true);
            payload.insert("stream_options", value!({"include_usage":true}));
        }
        if let Some(key) = self
            .prompt_cache_key
            .clone()
            .or_else(|| derive_prompt_cache_key(&self.messages, PROMPT_CACHE_KEY_MIN_CHARS))
            && !key.is_empty()
        {
            payload.insert("prompt_cache_key", key);
        }
        for (key, value) in &self.extra {
            payload.insert(key.as_str(), value.clone());
        }
        Ok(payload.into())
    }
}
