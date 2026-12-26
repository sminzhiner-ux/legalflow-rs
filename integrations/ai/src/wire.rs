//! Протоколы модели. Сессии, инструменты и ссылки на хранилища не передаются.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wire {
    Responses,
    Chat,
    Anthropic,
    Gemini,
    Ollama,
}

pub struct Answer {
    pub content: Option<String>,
    pub input: Option<u64>,
    pub output: Option<u64>,
}

impl Wire {
    pub fn suffix(self, model: &str) -> String {
        match self {
            Self::Responses => "/v1/responses".into(),
            Self::Chat => "/v1/chat/completions".into(),
            Self::Anthropic => "/v1/messages".into(),
            Self::Gemini => format!("/v1beta/models/{model}:generateContent"),
            Self::Ollama => "/api/chat".into(),
        }
    }

    pub fn request(self, model: &str, text: &str, direct: bool) -> Value {
        let messages = json!([{"role":"user","content":text}]);
        match self {
            Self::Responses => json!({
                "model":model, "input":text, "store":false, "max_output_tokens":4096
            }),
            Self::Chat => {
                let mut body = json!({"model":model,"messages":messages,"stream":false});
                if direct {
                    body["store"] = json!(false);
                    body["max_completion_tokens"] = json!(4096);
                } else {
                    body["max_tokens"] = json!(4096);
                }
                body
            }
            Self::Anthropic => json!({"model":model, "messages":messages, "max_tokens":4096}),
            Self::Gemini => json!({
                "contents":[{"role":"user","parts":[{"text":text}]}],
                "generationConfig":{"maxOutputTokens":4096}
            }),
            Self::Ollama => json!({
                "model":model,"messages":messages,"stream":false,"options":{"num_predict":4096}
            }),
        }
    }

    pub fn answer(self, data: &Value) -> Answer {
        let one = |v: &Value| v.as_array().is_some_and(|a| a.len() == 1);
        let valid = match self {
            Self::Responses => true,
            Self::Chat => {
                let m = &data["choices"][0];
                one(&data["choices"])
                    && m["finish_reason"] == "stop"
                    && m["message"]["tool_calls"].is_null()
                    && m["message"]["function_call"].is_null()
                    && m["message"]["refusal"].is_null()
            }
            Self::Anthropic => {
                one(&data["content"])
                    && data["content"][0]["type"] == "text"
                    && data["stop_reason"] == "end_turn"
            }
            Self::Gemini => {
                one(&data["candidates"])
                    && one(&data["candidates"][0]["content"]["parts"])
                    && data["candidates"][0]["finishReason"] == "STOP"
            }
            Self::Ollama => data["done"] == true && data["message"]["tool_calls"].is_null(),
        };
        let usage = &data["usage"];
        let gemini = &data["usageMetadata"];
        let (content, input, output) = match self {
            Self::Responses => (
                data["output"].as_array().and_then(|items| {
                    let mut messages = items.iter().filter(|m| m["type"] == "message");
                    let first = messages.next()?;
                    let [part] = first["content"].as_array()?.as_slice() else {
                        return None;
                    };
                    if messages.next().is_some()
                        || part["type"] != "output_text"
                        || data["status"] != "completed"
                        || items
                            .iter()
                            .any(|v| v["type"] != "message" && v["type"] != "reasoning")
                    {
                        return None;
                    }
                    part["text"].as_str()
                }),
                &usage["input_tokens"],
                &usage["output_tokens"],
            ),
            Self::Chat => (
                data["choices"][0]["message"]["content"].as_str(),
                &usage["prompt_tokens"],
                &usage["completion_tokens"],
            ),
            Self::Anthropic => (
                data["content"][0]["text"].as_str(),
                &usage["input_tokens"],
                &usage["output_tokens"],
            ),
            Self::Gemini => (
                data["candidates"][0]["content"]["parts"][0]["text"].as_str(),
                &gemini["promptTokenCount"],
                &gemini["candidatesTokenCount"],
            ),
            Self::Ollama => (
                data["message"]["content"].as_str(),
                &data["prompt_eval_count"],
                &data["eval_count"],
            ),
        };
        Answer {
            content: content.filter(|_| valid).map(str::to_owned),
            input: input.as_u64(),
            output: output.as_u64(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_calls_have_no_memory_or_tools() {
        for wire in [Wire::Responses, Wire::Chat, Wire::Anthropic, Wire::Gemini] {
            let body = wire.request("demo", "Учебная запись", true);
            assert!(body["tools"].is_null());
            assert!(body["previous_response_id"].is_null());
            if matches!(wire, Wire::Chat | Wire::Responses) {
                assert_eq!(body["store"], false);
            }
        }
    }

    #[test]
    fn rejects_calls_refusals_and_multiple_messages() {
        let output = json!({"type":"message","content":[{"type":"output_text","text":"one"}]});
        for extra in [output.clone(), json!({"type":"function_call"})] {
            let data = json!({"output":[output,extra],"status":"completed"});
            assert!(Wire::Responses.answer(&data).content.is_none());
        }
        let msg = json!({"content":"one","refusal":"No"});
        let data = json!({"choices":[{"message":msg, "finish_reason":"stop"}]});
        assert!(Wire::Chat.answer(&data).content.is_none());
    }
}
