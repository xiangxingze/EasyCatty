//! WinHTTP reads arbitrary byte boundaries. Only complete turns can produce executable tools.
use super::ApiFormat;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Default)]
struct Call {
    id: String,
    name: String,
    arguments: String,
}

#[derive(Default)]
pub(super) struct Decoder {
    pending: Vec<u8>,
    plain_json: bool,
    data: String,
    text: String,
    reasoning: String,
    calls: BTreeMap<u64, Call>,
    completed: Option<Value>,
}

impl Decoder {
    pub fn feed(
        &mut self,
        format: ApiFormat,
        bytes: &[u8],
        delta: &mut String,
    ) -> Result<bool, String> {
        if self.pending.is_empty()
            && self.data.is_empty()
            && bytes.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'{')
        {
            // Some compatible endpoints ignore stream:true and return one JSON document.
            self.plain_json = true;
        }
        if self.plain_json {
            self.pending.extend_from_slice(bytes);
            return Ok(false);
        }
        for piece in bytes.split_inclusive(|c| *c == b'\n') {
            self.pending.extend_from_slice(piece);
            if piece.last() != Some(&b'\n') {
                continue;
            }
            let line = std::str::from_utf8(&self.pending)
                .map_err(|_| "模型返回无效的 UTF-8。")?
                .trim_end_matches(['\r', '\n']);
            if let Some(data) = line.strip_prefix("data:") {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(data.trim_start());
            } else if line.is_empty() && !self.data.is_empty() {
                let data = std::mem::take(&mut self.data);
                if data.trim() == "[DONE]" {
                    if format != ApiFormat::ChatCompletions {
                        return Err("Responses 未返回完整的结束事件。".into());
                    }
                    self.finish_chat();
                } else {
                    let event: Value =
                        serde_json::from_str(&data).map_err(|_| "模型返回了无效的流式事件。")?;
                    if !event["error"].is_null() || event["type"] == "error" {
                        return Err("模型服务返回错误，请检查模型和接口设置。".into());
                    }
                    match format {
                        ApiFormat::ChatCompletions => self.chat(&event, delta)?,
                        ApiFormat::Responses => self.responses(&event, delta)?,
                    }
                }
            }
            self.pending.clear();
            if self.completed.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn responses(&mut self, event: &Value, delta: &mut String) -> Result<(), String> {
        match event["type"].as_str() {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                delta.push_str(event["delta"].as_str().unwrap_or_default());
            }
            // Use the authoritative ordered output, including reasoning and complete arguments.
            Some("response.completed") => self.completed = Some(event["response"].clone()),
            Some("response.failed" | "response.incomplete") => {
                return Err("模型未完成本轮回复。".into());
            }
            _ => {}
        }
        Ok(())
    }

    fn chat(&mut self, event: &Value, delta: &mut String) -> Result<(), String> {
        let choice = &event["choices"][0];
        let part = &choice["delta"];
        if let Some(s) = part["content"]
            .as_str()
            .or_else(|| part["refusal"].as_str())
        {
            self.text.push_str(s);
            delta.push_str(s);
        }
        if let Some(s) = part["reasoning_content"].as_str() {
            self.reasoning.push_str(s);
        }
        for fragment in part["tool_calls"].as_array().into_iter().flatten() {
            let index = fragment["index"].as_u64().ok_or("工具调用缺少序号。")?;
            let call = self.calls.entry(index).or_default();
            if let Some(id) = fragment["id"].as_str() {
                call.id = id.to_owned();
            }
            let f = &fragment["function"];
            call.name.push_str(f["name"].as_str().unwrap_or_default());
            call.arguments
                .push_str(f["arguments"].as_str().unwrap_or_default());
        }
        match choice["finish_reason"].as_str() {
            Some("stop" | "tool_calls") => self.finish_chat(),
            Some(reason) if !reason.is_empty() => {
                return Err("模型回复被截断或拦截，未执行命令。".into());
            }
            _ => {}
        }
        Ok(())
    }

    fn finish_chat(&mut self) {
        let mut msg = json!({"role": "assistant", "content":self.text});
        if !self.reasoning.is_empty() {
            msg["reasoning_content"] = std::mem::take(&mut self.reasoning).into();
        }
        if !self.calls.is_empty() {
            msg["tool_calls"] = Value::Array(
                self.calls
                    .values()
                    .map(|c| {
                        json!({
                            "id": c.id, "type":"function",
                            "function": {"name":c.name,"arguments":c.arguments}
                        })
                    })
                    .collect(),
            );
        }
        self.completed = Some(json!({"choices":[{"message":msg}]}));
    }

    pub fn finish(self) -> Result<Value, String> {
        if self.plain_json {
            return serde_json::from_slice(&self.pending)
                .map_err(|_| "模型响应不是有效的 JSON。".into());
        }
        self.completed
            .ok_or_else(|| "模型响应流未正常结束，请检查请求协议或重试。".into())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse_llm_turn, parse_responses};
    use super::*;

    #[test]
    fn chat_reassembles_split_utf8_and_interleaved_calls_in_index_order() {
        let mut decoder = Decoder::default();
        let mut text = String::new();
        for delta in [
            json!({"content":"先看", "reasoning_content":"private", "tool_calls":[
                {"index":0,"id":"a","function":{"name":"run_command","arguments":"{\"comm"}},
                {"index":1,"id":"b","function":{"name":"run_command","arguments":"{\"command\":\"l"}}
            ]}),
            json!({"content":"目录", "tool_calls":[
                {"index":1,"function":{"arguments":"s\"}"}},
                {"index":0,"function":{"arguments":"and\":\"pwd\"}"}}
            ]}),
        ] {
            let event = json!({"choices":[{"delta":delta}]});
            for byte in format!(":ping\r\ndata: {event}\r\n\r\n").bytes() {
                assert!(
                    !decoder
                        .feed(ApiFormat::ChatCompletions, &[byte], &mut text)
                        .unwrap()
                );
            }
        }
        assert_eq!(text, "先看目录");
        assert!(
            decoder
                .feed(ApiFormat::ChatCompletions, b"data: [DONE]\n\n", &mut text)
                .unwrap()
        );
        let turn = parse_llm_turn(&decoder.finish().unwrap()).unwrap();
        assert_eq!(turn.content, text);
        assert_eq!(turn.tool_calls[0].action.description(), "pwd");
        assert_eq!(turn.tool_calls[1].action.description(), "ls");
        assert_eq!(turn.history[0]["reasoning_content"], "private");
    }

    #[test]
    fn responses_preview_is_separate_from_the_committed_output() {
        let mut decoder = Decoder::default();
        let mut text = String::new();
        let events = [
            json!({"type":"response.output_text.delta","delta":"检查中"}),
            json!({"type":"response.function_call_arguments.delta","delta":"{\"command\":"}),
            json!({"type":"response.completed","response":{"output":[
                {"type":"reasoning","summary":[]},
                {"type":"message","content":[{"type":"output_text","text":"检查中"}]},
                {"type":"function_call","name":"run_command","call_id":"c1","arguments":"{\"command\":\"pwd\"}"}
            ]}}),
        ];
        for (i, event) in events.iter().enumerate() {
            let frame = format!("event: {}\ndata: {event}\n\n", event["type"]);
            assert_eq!(
                decoder
                    .feed(ApiFormat::Responses, frame.as_bytes(), &mut text)
                    .unwrap(),
                i == 2
            );
            assert_eq!(text, "检查中");
        }
        let turn = parse_responses(&decoder.finish().unwrap()).unwrap();
        assert_eq!(turn.history[0]["type"], "reasoning");
        assert_eq!(turn.tool_calls[0].id, "c1");
        assert_eq!(turn.content, text);
    }

    #[test]
    fn premature_eof_and_incomplete_streams_cannot_commit_tools() {
        let mut decoder = Decoder::default();
        let mut text = String::new();
        decoder
            .feed(
                ApiFormat::ChatCompletions,
                b"data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
                &mut text,
            )
            .unwrap();
        assert_eq!(text, "partial");
        assert!(decoder.finish().is_err());
        for (format, event) in [
            (ApiFormat::Responses, json!({"type":"response.incomplete"})),
            (
                ApiFormat::ChatCompletions,
                json!({"choices":[{"finish_reason":"length"}]}),
            ),
            (
                ApiFormat::ChatCompletions,
                json!({"error":{"message":"private"}}),
            ),
        ] {
            let frame = format!("data: {event}\n\n");
            let err = Decoder::default()
                .feed(format, frame.as_bytes(), &mut text)
                .unwrap_err();
            assert!(!err.contains("private"));
        }
    }
}
