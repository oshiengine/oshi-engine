# LLM providers

Every model call goes through `oshi-llm`. Nothing else in the engine speaks HTTP to a model.

## Routes

`LlmRouter::from_config` builds handles from `[llm]`: `chat` (her voice), `background` (memory, appraisal, stance; falls back to `chat`) and the optional `embedding`, `vision` (describes photos) and `transcription` (voice messages). Routes that name the same provider share one client, so `max_concurrency` limits the whole engine. Anthropic and Google kinds are planned and fail with a config error today.

`api_key_env` is looked up in the process environment and the env file (`from_config_env`). When `[llm]` is saved, the engine builds a new router with `LlmRouter::rebuild` and swaps it in; `Engine::llm()` hands out the current one. A provider whose settings did not change keeps its client and its concurrency limit. A router that fails to build rejects the save.

## OpenAI-compatible client

`OpenAiCompatible` works with llama.cpp, Ollama, vLLM, LM Studio, OpenRouter and OpenAI.

- `POST /chat/completions` with and without streaming, `GET /models`, `POST /embeddings`, `POST /audio/transcriptions` (multipart `file`, `model`, optional `language`; answers `{"text"}`; works with OpenAI, OpenRouter `openai/whisper-1`, whisper.cpp server and faster-whisper-server).
- A `ChatMessage` with `images` is sent as content parts: `[{"type": "text"}, {"type": "image_url", "image_url": {"url": "data:image/jpeg;base64,..."}}]`.
- Streaming parses SSE, hides `reasoning_content`, and assembles tool-call fragments by index. Dropping the stream cancels the request and frees the concurrency permit.
- Retries (up to 2) on connect errors, 429 and 502/503/504, honouring `Retry-After` up to 10 s. Streams retry only before the first byte.
- Errors: 401/403 unauthorized, 429/503 and connect failures unavailable, 504 and idle timeouts timeout, anything else backend. A context-length 400 is detected by `is_context_overflow`.
- `api.openai.com` gets `max_completion_tokens` instead of `max_tokens`, and no sampling fields for o-series and gpt-5 models. A `null` in a profile's `extra` removes that key from the body.

## Model profiles

`assets/prompts/models/*.toml`: default, qwen, llama, mistral, mistral-nemo, gemma, deepseek, gpt, claude, gemini. The profile comes from `llm.chat.profile`, or the longest `matches` substring of the model name. Files in `<data>/prompts/models/` are merged into the built-in profile with the same id, so they only need the keys they change.

| Key | Effect |
|---|---|
| `system_prompt` | prepended to the system message; fixes habits of that family |
| `system_role = false` | system text is folded into the first user message (Gemma) |
| `alternate_roles = true` | consecutive same-role messages are merged, speakers prefixed |
| `native_tools = false` | tools are described in text and calls parsed from `<tool_call>` markup; a `[Result of` stop sequence keeps the model from inventing results |
| `json_mode` | `response_format: json_object` for background calls |
| `strip_thinking`, `thinking_tags` | reasoning blocks are removed from replies and streams |
| `thinking_prefilled = true` | the template opens `<think>` itself (DeepSeek R1); text is held until `</think>` |
| `context_window`, `max_output_tokens`, `temperature`, `top_p`, `stop`, `extra` | request defaults; route keys override them |

## ModelHandle

- `stream` and `complete` apply the profile, then post-process: thinking removed, tool-call markup pulled out of text when the server returned none, and a tool tag cut off at the end (`[TOOL_C`) dropped.
- `complete_json` is for background work: it skips the chat-style profile prompt, caps temperature at 0.5, allows at least 1024 output tokens, parses leniently with `extract_json`, and retries once with a "valid JSON only" nudge (and without json_mode if the server rejects it).
- `complete_plain` writes the short memory and user profiles: no profile prompt, no tools, temperature capped at 0.5. The memory code raises the output budget to fit the note (`with_min_output_tokens`), so a small chat `max_output_tokens` does not cut notes short.
- `describe_image` sends one image with the `describe_image.md` prompt, skips the profile prompt and caps the temperature at 0.3. Images over 12 MB are not sent.
- `TranscriptionHandle::transcribe` names the upload after its type (`voice.ogg`, `audio.m4a`), since speech servers pick the decoder by extension.
- `EmbeddingHandle` batches by 32. Vectors longer than `dimensions` are cut and renormalised; shorter ones are a config error.
