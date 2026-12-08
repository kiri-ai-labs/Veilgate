# MIGRATION_NOTES

## Stage 1
- Layout follows the tree supplied by the user (10 crates + veilgate-tests).
- **Port**: Python hard-codes 7632 (main.py, README, vite.config.ts). The user asked for 7126 explicitly; Rust defaults to 7126. Docker's GATEWAY_PORT still overrides. Frontend is untouched (its dev proxy default only matters for `npm run dev`).
- Python has 34 test files (prompt said ~50), 11,836 lines, 81 route decorators.
- Tree lists sustainability.rs as 新增 but the rules say leave it empty: left empty.
- Tree lists thinking.rs under privacy (Python: analysis/thinking.py) and reasoning.rs under providers (providers/reasoning.py).
- Tree has no equivalent for Python's routing/config.py inside routing; it lives in veilgate-config/routing.rs as the tree says.
- Tree files with no Python counterpart (message.rs, model.rs, usage.rs, id.rs, defaults.rs, auth.rs, budget.rs, memory.rs, embeddings.rs, sse.rs, extract/client_ip.rs, middleware/*): logic will be extracted from gateway.py/usage.py/openai_routes.py in the relevant stage.

## Endpoint inventory (Python, 81 decorators)
```
user_routes.py: router = APIRouter(prefix="/v1/veilgate")
user_routes.py: @router.get("/users")
user_routes.py: @router.patch("/users/{user_id}")
user_routes.py: @router.post("/users/{user_id}/reset-password")
user_routes.py: @router.delete("/users/{user_id}", status_code=204)
user_routes.py: @router.get("/settings")
user_routes.py: @router.put("/settings")
user_routes.py: @router.get("/sso")
user_routes.py: @router.put("/sso")
user_routes.py: @router.post("/sso/test")
prompt_routes.py: router = APIRouter(prefix="/v1/veilgate")
prompt_routes.py: @router.get("/auth/me/instructions")
prompt_routes.py: @router.put("/auth/me/instructions")
prompt_routes.py: @router.get("/system-prompt")
prompt_routes.py: @router.put("/system-prompt")
sharing_routes.py: router = APIRouter(prefix="/v1/veilgate")
sharing_routes.py: @router.post("/shares")
sharing_routes.py: @router.get("/shares")
sharing_routes.py: @router.delete("/shares/{share_id}", status_code=204)
sharing_routes.py: @router.get("/shares/{share_id}")
sharing_routes.py: @router.post("/shared-chats", status_code=201)
sharing_routes.py: @router.patch("/shared-chats/{chat_id}")
sharing_routes.py: @router.delete("/shared-chats/{chat_id}")
openai_routes.py: router = APIRouter()
openai_routes.py: @router.get("/v1/models")
openai_routes.py: @router.post("/v1/chat/completions", response_model=None)
openai_routes.py: @router.post("/v1/embeddings", response_model=None)
tool_routes.py: router = APIRouter(prefix="/v1/veilgate")
tool_routes.py: @router.get("/tools")
tool_routes.py: @router.post("/tools")
tool_routes.py: @router.put("/tools/{item_id}")
tool_routes.py: @router.delete("/tools/{item_id}")
tool_routes.py: @router.post("/mcp-servers")
tool_routes.py: @router.put("/mcp-servers/{item_id}")
tool_routes.py: @router.post("/mcp-servers/{item_id}/refresh")
tool_routes.py: @router.delete("/mcp-servers/{item_id}")
tool_routes.py: @router.post("/agents")
tool_routes.py: @router.put("/agents/{item_id}")
tool_routes.py: @router.delete("/agents/{item_id}")
tool_routes.py: @router.post("/tools/run")
tool_routes.py: @router.post("/tools/test")
routes.py: router = APIRouter()
routes.py: @router.get("/health")
routes.py: @router.get("/ready")
routes.py: @router.get("/v1/veilgate/config")
routes.py: @router.get("/v1/veilgate/providers")
routes.py: @router.get("/v1/veilgate/stats")
routes.py: @router.get("/v1/veilgate/requests")
routes.py: @router.post("/v1/veilgate/feedback", status_code=204)
routes.py: @router.get("/v1/veilgate/audit", response_model=None)
routes.py: @router.get("/v1/veilgate/audit/verify")
routes.py: @router.post("/v1/veilgate/keys", status_code=201)
routes.py: @router.get("/v1/veilgate/keys")
routes.py: @router.get("/v1/veilgate/redaction-types")
routes.py: @router.put("/v1/veilgate/keys/{key_id}/redaction")
routes.py: @router.delete("/v1/veilgate/keys/{key_id}", status_code=204)
routes.py: @router.get("/v1/veilgate/whoami")
routes.py: @router.post("/v1/veilgate/memory")
routes.py: @router.post("/v1/veilgate/chat", response_model=ChatResponse)
routes.py: @router.post("/v1/veilgate/chat/stream")
pricing_routes.py: router = APIRouter(prefix="/v1/veilgate/pricing")
pricing_routes.py: @router.get("")
pricing_routes.py: @router.put("")
pricing_routes.py: @router.get("/match")
conversation_routes.py: router = APIRouter(prefix="/v1/veilgate/conversations")
conversation_routes.py: @router.get("")
conversation_routes.py: @router.post("/sync")
model_routes.py: router = APIRouter(prefix="/v1/veilgate/models")
model_routes.py: @router.get("")
model_routes.py: @router.put("")
model_routes.py: @router.post("/test")
model_routes.py: @router.post("/list")
auth_routes.py: router = APIRouter(prefix="/v1/veilgate/auth")
auth_routes.py: @router.get("/status")
auth_routes.py: @router.get("/oidc/start")
auth_routes.py: @router.get("/oidc/callback")
auth_routes.py: @router.post("/oidc/link")
auth_routes.py: @router.post("/oidc/link/complete")
auth_routes.py: @router.delete("/me/sso")
auth_routes.py: @router.post("/register", status_code=201)
auth_routes.py: @router.post("/login")
auth_routes.py: @router.post("/logout", status_code=204)
auth_routes.py: @router.get("/me")
auth_routes.py: @router.put("/me/avatar")
auth_routes.py: @router.put("/me/password", status_code=204)
auth_routes.py: @router.delete("/me", status_code=204)
privacy_routes.py: router = APIRouter(prefix="/v1/veilgate/privacy")
privacy_routes.py: @router.get("/redaction")
privacy_routes.py: @router.put("/redaction")
privacy_routes.py: @router.get("")
privacy_routes.py: @router.put("")
privacy_routes.py: @router.post("/test")
```

## Stage 2: core + config
- **Settings loader is hand-written, not figment.** figment's Env provider guesses types, so a string value such as `LOCAL_API_KEY=12345` or `SECRET_KEY=007` would be parsed as a number and fail to deserialize into a String. Python reads every value as text and then validates, so the loader does the same (case-insensitive names, process env beats `.env`, unknown names ignored, empty value is a value, same `ge/gt/le` constraints and bool spellings). The `figment` dependency was removed from `veilgate-config`.
- `.env` is read from the working directory by the CLI (Python resolved it relative to the source tree). Parsing covers comments, `export`, quotes, inline ` #` comments; multi-line values and `${VAR}` interpolation of python-dotenv are not supported.
- `Reasoning` (level/style/prefilled, `level_for`, `thinks`) lives in `veilgate-core::model` because `ModelConfig` embeds it and config may not depend on providers. The "ways to try" logic stays for `veilgate-providers/reasoning.rs`.
- `RequestAnalysis` (analysis/schemas.py) goes to `veilgate-privacy/schemas.rs` per the tree; `TokenUsage` is in core.
- `http_error_for` (api/errors.py) is deferred to `veilgate-api/error.rs`; core exposes `GatewayError` with the same class hierarchy via `is_invalid_request()` / `is_provider_request_error()`.
- Routing-config validation messages match Python's text; pydantic's wrapping ("1 validation error for RoutingConfig ...") is not reproduced. The one place a message is shown to a user is settings errors at startup.
- Ported tests: `test_config.py` (1/1), `test_routing.py` config-only cases (example file, 4 invalid configs, duplicate names). The `RuleEngine`/gateway/dependency tests of that file move to stage 6/7.

## Stage 3: veilgate-privacy

### Decisions and deviations
- **`fancy-regex`, not `regex`, runs the detectors.** 11 patterns in `pii.py` and 2 in `complexity.py` use lookaround (`(?<![A-Za-z0-9_])`, `架構(?!是什麼…)`), which the `regex` crate cannot express. The task said to stop and report when a Python facility has no crate; the user was asked and left the choice to us (fancy-regex = the closest, character-for-character port). The patterns in `pii/patterns.rs` and the pattern blocks of `complexity.rs`, `guard.rs`, `rules/mod.rs` are **generated from the Python modules** (final `.pattern` strings and flags), then only converted for dialect: `\uXXXX` → `\x{XXXX}`, `\Z` → `\z`, flags → `(?i)`/`(?m)`. Patterns without lookaround (placeholders, boundaries) use `regex`.
- **Differential check.** The same 4,600 inputs (600 labelled complexity cases + 4,000 random combinations of PII fragments, fullwidth digits, PEM blocks, injection phrases) were run through Python and Rust: `find_personal_data` (type, char offsets, value), `assess_complexity` (complexity, certain, follow_up) and `check_injection` agree on all of them. The harness is scratch tooling, not part of the repo.
- **Offsets are byte offsets** in Rust (Python: code points). Anything that returns positions to a client must convert (none does so far).
- **Global finder registry.** Python keeps `register_finder`/`set_custom_finder` as module globals. Rust keeps the same functions over a `RwLock` registry, plus `FindOptions { custom: Installed | Only(..), entities }` for per-call overrides. Tests that touch the registry hold `pii::testing::lock()` (Rust runs tests in parallel; Python does not).
- **`PersonalDataMatch.type` is `kind`** (`type` is a Rust keyword).
- **Non-ASCII digits.** `\d` matches any Unicode decimal digit in both languages; Python's `int()` then converts it. `pii::digit_value` covers `0-9`, fullwidth and the common script blocks (Arabic-Indic, Devanagari, Thai, …); a digit outside that table fails validation instead of being converted.
- **`casefold` → `to_lowercase`** (differs only for characters like ß); **`splitlines` → `lines()`** (Python also splits on `\v`, `\f`, `\x1c-\x1e`, U+2028/9); thinking tags are matched on an ASCII-lowercased copy so byte offsets stay aligned (Python lowercases the whole text; the tags are ASCII, results are the same).
- **`RequestAnalyzer.analyze` is split.** Calling the provider is IO and the privacy crate must not do IO (nor depend on providers). `privacy::analyzer` holds `extract_json_object`, `analysis_messages` and `parse_analysis`; the provider call is written in `veilgate-services` (stage 7).
- **`RequestAnalysis` validation** is serde's strict typing. pydantic's lax coercion (`"true"` → `true`, `"3"` → 3) is not reproduced; the model is asked for exact JSON.
- **Custom rules** (`rules/custom.rs`): user regexes are compiled with `fancy-regex`, so the accepted syntax is Rust-flavoured, close to Python's but not identical; error text for a bad pattern differs from Python's `re.error`. Validation messages (`Use letters, digits…`, `Rule names must be different`…) match; pydantic's `Value error, ` prefix is for the API layer to add.
- **`GatewayError::Value`** was added to core for plain Python `ValueError`s (mapped to 503, like `GatewayConfigurationError`).
- **`sha2`** is used for the analysis-cache key (SHA-256, as in Python).
- **NER** (`pii/ner.rs`, feature `ner`, off by default) holds the interface the task asked for (`NerEngine` trait) plus the logic around it (script routing for several languages, entity mapping, product-name exception, overlap rule). No engine is implemented; there is no Presidio in Rust. Its tests only run with `--features ner`.
- `analysis/prompts.py` and `analysis/thinking.py` are generated/ported as the tree says (`prompts.rs`, `thinking.rs` in privacy). `Reasoning.thinking()`, `Thinking` and `ways()` from `providers/reasoning.py` belong to stage 4.

### Test mapping (Python test file → Rust location), status after stage 3
| Python test file | Rust | Status |
| --- | --- | --- |
| `test_pii.py` | `privacy/src/pii/tests.rs` | all ported (18 Rust tests cover every case, parametrized ones loop over the same inputs) |
| `test_redaction.py` | `privacy/src/redaction/tests.rs` | all 5 ported |
| `test_complexity.py` | `privacy/src/complexity/tests.rs` | ported: 600-case corpus ×2, examples, instruction-line cases. **Not yet:** the 3 gateway tests (hybrid/rules-overrule/follow-up) → stage 7 |
| `test_guard.py` | `privacy/src/guard/tests.rs` | ported: injection signals, ordinary requests, output guard, streaming, reformatted values. **Not yet:** flag/local/block modes, only-user-messages, answers-not-redacted, gateway output redaction, stream guard (stage 7); audit chain + tampering (stage 5); audit endpoints and HTTP 400 (stage 9) |
| `test_analyzer.py` | `privacy/src/analyzer/tests.rs` | pure parts ported; provider call asserts (`provider.calls[0]["model"]`) → stage 7 |
| `test_privacy_rules.py` | `privacy/src/rules/custom.rs` (tests) | the 2 unit tests ported; the 5 API/gateway tests → stage 9 |
| `test_analysis_fast_path.py` | `rules/mod.rs`, `cache.rs` (tests) | all 8 ported (5 task-type cases, 1 length, 3 cache) |
| `test_ner.py` | `privacy/src/pii/ner.rs` (tests, `--features ner`) | 4 of 5 ported. **Not ported:** `test_missing_presidio_gives_an_install_hint` (tests the Python import of an optional package; no Rust equivalent) |
| `test_thinking.py` | `privacy/src/thinking.rs`, `analyzer/tests.rs` | ported: split/strip, stream filter (4), analysis extraction (3). **Not yet:** `ways`/`Reasoning.thinking` (stage 4), provider retry tests with `ProxyClient` (stage 4), analysis-step options, answer/stream/reset tests, system-prompt-not-analyzed (stage 7), diagnose CLI (stage 8) |
| `test_redaction_choice.py` | — | HTTP-level; stage 9 |
| `test_prompts.py` | — | HTTP-level (prompt routes); stage 9 |

## Stage 4: veilgate-providers

### Decisions and deviations
- **No `openai` SDK in Rust, so the client is `reqwest` (rustls) written to behave like it.** Reproduced, because the gateway depends on them: base URL default `https://api.openai.com/v1`; bearer auth; `extra_body` merged into the top level of the JSON body (this is what makes the LiteLLM "wrapped" way work); retries (`max_retries`, default from `MAX_RETRIES`) on connection errors, 408/409/429 and 5xx with 0.5 s·2ⁿ backoff capped at 8 s and 25 % jitter, honouring `x-should-retry`, `retry-after-ms` and `retry-after` (≤ 60 s); error text `Error code: <status> - <body>`; `timeout` = connect timeout and idle-between-bytes timeout (httpx semantics), not a total deadline, so long streams are not cut. Not reproduced: `Retry-After` as an HTTP date; the SDK's default `encoding_format=base64` for embeddings (the server's float output is the same data).
- **Error type.** `ProviderError { Status{status,message,body}, Connection, Timeout, Api }` stands for `openai.APIStatusError / APIConnectionError / APITimeoutError / APIError`. `is_outage()` is `services/resilience.py::is_outage` (connection, timeout, 429, ≥ 500) and is reused by the circuit breaker in stage 6. The conversion to `GatewayError` (and `http_error_for`) happens in services/api.
- **Completions and chunks are the response JSON** (`ChatCompletion(Value)`, `ChatCompletionChunk(Value)`) with accessors (`content`, `reasoning` = `reasoning_content` then `reasoning`, `tool_calls`, `finish_reason`, `usage`, …). Unknown fields therefore survive into `model_dump()`-style output, as with the SDK models.
- **`#[async_trait]`** is used for the `Provider` trait so the gateway can hold `Arc<dyn Provider>` (local / cloud maps, as Python does). `async-trait` and `bytes` are small additions to the stack list; `wiremock` (already planned for stage 9) is a dev-dependency here.
- `Thinking` and `Reasoning::thinking()` live in `veilgate-core` (config embeds `Reasoning`); `ways()`/`Way` live in `providers/reasoning.rs`.
- The thinking-way memory and the "model refused temperature" memory are per provider instance, like Python's.
- Stream errors: an `error` object inside an SSE event ends the stream with `ProviderError::Api` *after* the chunks that came before it (the SDK raises `APIError`, which is not an outage).

### Test mapping, added in stage 4
| Python test file | Rust | Status |
| --- | --- | --- |
| `test_provider_temperature.py` | `providers/src/openai_compat/tests.rs` | both tests ported. The Python fake replaces the SDK client; Rust checks the same behaviour on the wire with a fake HTTP server. |
| `test_thinking.py` (ways, `Reasoning.thinking`, `ProxyClient` retry tests) | `providers/src/reasoning.rs`, `core/src/model.rs`, `providers/src/openai_compat/tests.rs` | all ported: ways by locality, per-way fields, "not changed in place", nothing asked until a level is chosen, way found and remembered, bare field needs one call, prompt switch as last resort, no way works → goes without and is not retried, a real 500 is not mistaken for a refused field |
| `test_embeddings.py` | provider half in `openai_compat/tests.rs` (`embeddings_go_to_the_embeddings_endpoint`) | the three HTTP tests (local-only embeddings, configured name, unknown/unconfigured model) → stage 9 |
| (no Python test) | `openai_compat/tests.rs`, `sse.rs` | added: request shape, retry/backoff, `x-should-retry`, connection error, timeout, SSE streaming incl. `[DONE]`, usage chunk, `reasoning_content`, error inside a stream, health check |

## Stage 5: veilgate-store

### Decisions and deviations
- **Compatibility with Python-made databases.** Migrations `0001`–`0004` hold the Python `SCHEMA` verbatim (`CREATE … IF NOT EXISTS`), so a database made by the Python gateway opens untouched; sqlx only adds its own `_sqlx_migrations` table, which Python ignores. Columns that Python added later (`_ADDED_COLUMNS`) and the two extra indexes are applied after the migrations by `Store::migrate`, exactly as `UsageStore._migrate` does (`PRAGMA table_info` then `ALTER TABLE … ADD COLUMN`). Connection options follow Python: foreign keys on, busy timeout 30 s, WAL for files.
- **Both directions were checked with Python's own code.** `gen/make_fixture.py` (kept out of the zip's crates, but in the repo's `gen/`) builds a database + `secret.key` with the Python store (users, session, API key, requests, feedback, audit entries with awkward JSON, sealed model settings, encrypted conversation and shared-chat blobs, a tool item); `tests/python_compat.rs` opens it in Rust: logins (scrypt), sessions, API-key lookup, audit-chain verification, decrypting the sealed cloud key and blobs, stats. The reverse (`writes_a_database_for_python` + `gen/check_python_reads_rust.py`) was run by hand: Python logs in to a Rust-made user, verifies a Rust-written audit chain and opens a Rust-sealed value.
- **Audit hash.** `pyjson::canonical` writes JSON the way `json.dumps(sort_keys=True, ensure_ascii=False, separators=(",", ":"))` does, including `repr(float)` (`1e-05`, `1e+16`, `2.0`). `serde_json`'s `float_roundtrip` feature is on so re-read floats are bit-identical. A unit test and `hash_matches_pythons_for_awkward_details` compare against hashes computed by Python. Ints beyond 64 bits (Python big ints) are not supported.
- **scrypt.** Same `scrypt$N$r$p$b64(salt)$b64(digest)` format and parameters (N=2¹⁴, r=8, p=1, 64-byte digest). Verification also accepts other power-of-two `N` stored in a hash; a non-power-of-two `N` is treated as a non-matching hash (the `scrypt` crate takes `log N`). Hashing runs on `spawn_blocking`; the dummy hash for unknown usernames is computed when the store opens.
- **Fernet.** The `fernet` crate (same token format) with `enc:v1:`; `SECRET_KEY` → `urlsafe_b64(sha256(key))`; `secret.key` is created with `O_EXCL`, mode 0600 (Unix). `SecretBox::decrypt` returns `None` where Python raises `InvalidToken`.
- **Async instead of threads.** Python runs each store method in `asyncio.to_thread` under one lock; here `sqlx` with a small pool (1 connection for `:memory:`). `BEGIN IMMEDIATE` is used where Python uses it (audit append, create user, update user, SSO, link, conversation sync, shared-chat update, delete user).
- **Returned shapes.** Rows that the API passes on as JSON (`stats`, `recent`, `price_usage`) are `serde_json` maps built from the SQL columns; users, API keys, shares, tool items and audit entries are typed structs with `Serialize` that give Python's dict keys. `month_cost_usd` is cast to REAL (Python shows `0` for an empty month, Rust `0.0`). `savings_usd` is always a float. `round(x, 1)` uses exact decimal rounding like Python.
- **`load_setting` is async** (Python's was sync). Errors are `StoreError` variants named after Python's exceptions (`UsernameTaken`, `AccountDisabled`, `LastAdministrator`, `IdentityTaken`, `StorageFull`, `UnknownUser` for `KeyError`, `DuplicateToolItem` for the `ValueError`).
- **`model_config`** is ported with serde + hand-written validation instead of pydantic: lengths, the extra-model id pattern, name/target lengths, list limits, unique extra ids, rules pointing at unknown models, and `order` repair are checked. Messages are readable but are not pydantic's `{"loc", "msg", "type"}` list; the API layer (stage 8) will wrap them in the 422 shape. Values are strictly typed (no `"1"` → `1` coercion). `sealed`/`unsealed`/`from_settings`/`to_routing`/`public_view` are line-for-line ports. `Principal` (`keys.py`) lives in `repo/api_keys.rs`.
- **Setting keys** used by later stages: `models`, `privacy`, `gateway`, `oidc`, `model_prices`, `system_prompt` (`MODELS_SETTING` is defined here; the others belong to their stages).

### Test mapping, added in stage 5
| Python test | Rust | Status |
| --- | --- | --- |
| `test_secret_box.py` (4) | `store/tests/secret_box.rs` | all ported (+ derivation matches a value sealed by Python) |
| `test_usage.py` | `store/tests/usage.rs`, `audit.rs` | ported: token_cost, stats totals/savings/daily/feedback, time-zone buckets, recent paging, store file created, audit chain from several writers, audit export order. **Not yet:** the gateway ones (cost/baseline & no message text, failed requests recorded, local saves vs baseline, cancelled mid-stream, completed stay completed) → stage 7; the HTTP ones (stats/requests/feedback endpoints, tracking disabled, OpenAI ids) → stage 9 |
| `test_keys.py` | `store/tests/usage.rs` | store halves ported (hashes only, revoke, month spend, scoping, monthly usage). **Not yet:** first key locks the gateway, admin/master keys, per-key rate limit, local-only/budget routing, throttling, rate-limiter sweep → stages 7–9 |
| `test_accounts.py` | `store/tests/accounts.rs` | ported: sessions expire, salted hashes, old database gains columns, first account/unique names, login/logout. **Not yet (HTTP):** status, registration, avatar validation, delete-account needs password, rate limits, health paths, config endpoints → stage 9 |
| `test_users.py` | `store/tests/accounts.rs` | store halves ported (change password, disabled, last administrator, budgets, list with usage). **Not yet:** HTTP/CLI parts (reset-password endpoint, audit events, settings toggle, CLI) → stages 8–9 |
| `test_conversations.py` | `store/tests/accounts.rs` | sync/privacy/storage-limit/delete-account halves ported. **Not yet:** compression + encryption, validation (422/413/507), unreadable skipped → stage 8/9 |
| `test_sharing.py` | `store/tests/accounts.rs` | store halves ported (share links, shared-chat members, update, leave). **Not yet:** HTTP, turn merging, snapshot view → stage 8/9 |
| `test_guard.py` (audit) | `store/tests/audit.rs` | chain and both tampering cases ported; "every request appends an entry" half needs the gateway (stage 7) |
| `test_models_config.py` | `store/tests/model_config.rs` | pure tests ported (presets, env seed, no cloud when disabled, analysis model, extra models and rules, unknown targets, display order). **Not yet:** all `ModelsEnv` HTTP tests and the gateway-wiring ones → stages 8–9 |
| (no Python test) | `store/tests/python_compat.rs`, `pyjson`, `repo::tests`, SSO/tool-item/settings tests | added |

## Stage 6 — routing + tools

### Decisions
- **reqwest split.** `rmcp` 3.12 depends on reqwest 0.13, the providers crate uses 0.12. The tools crate uses 0.13 on its own (the two never share a client type).
- **MCP** is `rmcp` (streamable HTTP client). One short connection per call/discovery, like the Python code. stdio servers stay unsupported (same as Python). The demo server (`examples/mcp_demo_server.rs`) is stateful rather than stateless+JSON; clients cannot tell.
- **SSRF guard.** `check_url` (scheme, no credentials, resolved addresses must be public unless the host is in `TOOL_ALLOWED_HOSTS`) plus a connect-time check in a custom DNS resolver (stops DNS rebinding — Python did the same in its transport). No proxies, no automatic redirects; tools follow ≤3 redirects and re-check each hop.
- `is_public` replicates Python `ipaddress` (`is_global and not is_multicast`, IPv4-mapped unwrapped); verified against an 856-address corpus produced by Python 3.13 (`tests/ip_corpus.txt`). Python versions differ on a few new ranges (3fff::/20 non-global, 5f00::/16 global in 3.13); the corpus pins 3.13 behavior.
- **Calculator** is a hand-written parser (BigInt ints / f64), no `eval`. Differences: error texts are not Python's `SyntaxError`/`ValueError` messages; `True`/`False` and bare function names are unsupported; results print like Python `str()` (`sqrt(16)+2**3` → `12.0`, Python returned `12.0` too, the test only compares `== 12`).
- `html.unescape` → `html-escape` crate; float→str via `pyfmt::float_repr`.
- Routing: `RuleEngine`, `CircuitBreaker` (time passed explicitly for tests).
- `core::pyfmt` (`float_repr`, `json_dumps`) was added; store re-uses it.

### Test mapping (stage 6)
| Python | Rust |
|---|---|
| test_tools::test_the_calculator_does_arithmetic_and_nothing_else | tools/tests/tools.rs::the_calculator_does_arithmetic_and_nothing_else |
| test_tools_cannot_reach_private_addresses | tools_cannot_reach_private_addresses |
| test_the_administrator_can_allow_a_private_host | the_administrator_can_allow_a_private_host (+ connect-time case `a_private_host_is_blocked_unless_allowed_even_by_name`) |
| test_settings_have_safe_defaults | tools_can_be_turned_off_and_have_safe_defaults |
| test_a_failing_tool_is_reported_to_the_model_not_raised (toolset part) | a_toolset_reports_failures_to_the_model_instead_of_raising |
| test_an_http_tool_is_made_run… (tool part) | an_http_tool_fills_placeholders…, http_tools_post_json_follow_redirects_and_report_errors |
| test_an_mcp_server_offers_its_tools (tool part) | tools/tests/mcp.rs (3 tests) |
| test_routing.py, test_resilience.py (engine/breaker) | routing/src/engine/tests.rs, resilience/tests.rs |
| (new) is_public vs Python | is_public_agrees_with_python_ipaddress |

Deferred to stages 7–9 (need gateway/API): the HTTP/CRUD halves of test_tools.py (saving/sharing/limits/agents/streaming/audit/OpenAI API), gateway-level parts of test_resilience.py.

## Stage 7 — services

Decisions and deviations:

- **Range validation of `ChatRequest`** (temperature 0..2, ≥1 message, …) is done by pydantic in Python; here it lives in the API layer (stage 8), so `GatewayService` takes an already-validated request.
- **Provider timeouts count as outages** (circuit breaker / fallback), matching Python where `APITimeoutError` is a subclass of `APIConnectionError`.
- **Unexpected errors** (Python `RuntimeError`/`TypeError`) are `GatewayError::Unexpected`; the API answers 502 with a generic message and the usage row stores the Python class name in `error` (`python_name()`).
- **OIDC** is implemented by hand (authorization code + PKCE, discovery, userinfo from the ID token payload, no signature check) because the Python code does exactly that; the `openidconnect` crate would add verification and change behaviour, so it is not used.
- **Rate limiter, authentication (`Access`), spending limits (`budget`) and memory request validation** were part of Python's API layer; they are HTTP-agnostic here (`veilgate-services`) and the API crate only maps them to responses. `sustainability.rs` stays empty.
- `PriceBook` ports `difflib.SequenceMatcher.ratio` exactly (same tie-breaking), so fuzzy matches agree with Python.
- The MCP demo server used by tools tests is stateful (unrelated to services).

Python test → Rust test (stage 7):

| Python | Rust |
|---|---|
| test_gateway.py (42 tests) | `services/tests/gateway.rs` (41; one parametrized case merged) |
| test_resilience.py, gateway half | `services/tests/resilience.rs` (is_outage / breaker already in routing) |
| test_pricing.py, pure parts | `services/tests/pricing.rs` (+ `pricing_corpus.json` generated from Python) |
| test_pricing.py, gateway+usage (3) | `services/tests/pricing_usage.rs` |
| test_oidc.py, service parts | `services/tests/oidc.rs` |
| access/ratelimit/budget/memory parts of test_api, test_keys, test_accounts | `services/tests/access.rs` |

Not ported yet (need the HTTP layer; stages 8–9): the route halves of test_oidc, test_accounts, test_api, test_keys, test_pricing; gateway-level parts of test_usage, test_guard, test_thinking, test_aliases, test_embeddings, test_provider_temperature, test_prompts, test_privacy_rules, test_redaction_choice, test_stream_route, test_openai_api.

## Stage 8 — API and CLI

Decisions and deviations:

- **Default port is 7126** (`veilgate serve`, flags/env `--host`/`HOST`, `--port`/`PORT`). The Python code hardcodes 7632 in `main.py` and the Dockerfile; change `PORT` to keep the old one. `veilgate` with no subcommand serves.
- **Static files** are served from disk (`STATIC_DIR`, default `frontend/dist`, only when it holds `index.html`) with Starlette's `StaticFiles(html=True)` semantics, instead of embedding with rust-embed. The frontend stays unchanged, so a rebuilt dashboard needs no recompile. (`rust-embed` stays a dependency of the API crate for the later Docker stage.)
- **No `/docs`, `/redoc`, `/openapi.json`.** FastAPI generated them; they are not part of the product API. The CSP exception for them is dropped with them (`test_api_docs_can_load_swagger_but_nothing_else_relaxes` is not applicable).
- **Validation errors (422)** keep FastAPI's shape (`{"detail":[{type,loc,msg,input}]}`) for the fields the dashboard shows, but the `msg`/`type` wording of pydantic is approximated. The frontend only reads `detail` as a string or `detail[0].msg`.
- **Error formats**: `{"detail": ...}` everywhere, except `/v1/chat/completions`, `/v1/embeddings` (`{"error": {message, type, code}}`) exactly as in Python. Authentication failures on the OpenAI routes keep Python's `{"detail": ...}`.
- **`/api` prefix** is stripped and remembered for callback URLs, as in `StripApiPrefix`. Security headers apply to every response.
- **Callback URL host** falls back to `testserver` when a request has no `Host` header (what Starlette's test client sends), so route tests match Python's expected URLs.
- A shared-chat merge error bumps `updated_at` (edge case, harmless).
- The model-probe test (`/models/test`) sends a real chat completion with temperature 0.2 through the provider; its error text says `Connection error: …` where the OpenAI SDK says `Connection error.`.
- **CLI**: `list-users`, `reset-password`, `make-admin`, `check-routing`, `diagnose-analysis` behave like `python -m veilgate.cli`. `diagnose-analysis` prints the setup and each message's result but **not** the raw per-call trace of the analysis model (Python monkey-patched `provider.complete`; the Rust gateway builds its providers internally and there is no injection point; adding one would change the architecture). Errors print the message alone and exit 1.
- NER `presidio` is unsupported in the Rust build (the privacy `ner` feature is an interface only).
- Test-only helpers in `veilgate-store` (`#[doc(hidden)]`): `dump_text`, `raw_exec`, `raw_count`, standing in for `sqlite3`'s `iterdump()` and direct SQL in the Python tests.

Python test → Rust test (stage 8):

| Python | Rust |
|---|---|
| test_keys.py (11; rate-limiter sweep test already in services/tests/access.rs) | `api/tests/keys.rs` (11) |
| test_api.py (health, per-IP limit, chat error mapping, /ready ×3, security headers) | `api/tests/api.rs` (10; the handler-level tests became HTTP-level plus `http_error_for` for the exception mapping) |
| test_accounts.py (route tests) | `api/tests/accounts.rs` (13); `test_sessions_expire`, `test_passwords_are_salted_hashes`, `test_existing_database_gains_the_avatar_column` are store tests (already in `store/tests/accounts.rs`) |
| test_users.py | `api/tests/users.rs` (9) + `cli/tests/cli.rs` (the CLI reset test, plus make-admin/unknown/short-password cases) |
| test_stream_route.py | `api/tests/stream_route.rs` (3) |
| test_prompts.py | `api/tests/prompts.rs` (8) |
| test_redaction_choice.py | `api/tests/redaction_choice.rs` (3) |
| test_privacy_rules.py (route/routing tests) | `api/tests/privacy_rules.rs` (5; rule-finder tests are in privacy). The concurrent-thread spying variant of `test_try_it_never_changes…` is checked after the preview instead (the preview uses its own finder and never touches the installed one) |
| test_models_config.py (HTTP tests, `cloud_from` routing) | `api/tests/models_config.rs` (14; stored-config tests already in `store/tests/model_config.rs`). The OpenAI-SDK fake client became a wiremock server |
| test_pricing.py (route test) | `api/tests/pricing.rs` |
| test_openai_api.py (15) | `api/tests/openai_api.rs` (15): the SDK is replaced by direct HTTP/SSE assertions on the same fields and headers |
| test_conversations.py | `api/tests/conversations.rs` (6) |
| test_sharing.py | `api/tests/sharing.rs` (3) |
| test_tools.py (HTTP/agent/MCP route tests) | `api/tests/tools_api.rs` (18). MCP tests run against the Rust demo server; it lists its tools alphabetically where the Python one listed them as defined, so that assertion compares sorted names |
| test_oidc.py (route tests) | `api/tests/oidc.rs` (14); the provider is a wiremock server on `http://127.0.0.1` |

Not ported (and why):

- `test_google_preset` (route half): needs the issuer `https://accounts.google.com`, which cannot be reached or mocked without injecting an HTTP transport into `OidcClient`; the issuer-without-scheme matching is covered in `services/tests/oidc.rs`.
- `test_api_docs_can_load_swagger_but_nothing_else_relaxes`: `/docs` and `/redoc` do not exist (see above).
- `test_settings_have_safe_defaults` is kept (in `tools_api.rs`).

## Stage 9 — remaining tests and the integration crate

Python test → Rust test (stage 9):

| Python | Rust |
|---|---|
| test_aliases.py (4) | `api/tests/aliases_embeddings.rs` (4) |
| test_embeddings.py (3) | `api/tests/aliases_embeddings.rs` (3) |
| test_usage.py (gateway and route tests; store tests were in stage 5) | `api/tests/usage_gateway.rs` (7) |
| test_guard.py, pure parts (`check_injection`, `OutputGuard`, audit chain, tampering) | `privacy/src/guard/tests.rs`, `store/tests/audit.rs` |
| test_guard.py, gateway and route parts (flag/local/block, user messages only, output redaction, streams, audit endpoints, HTTP 400, reformatted numbers) | `api/tests/guard_gateway.rs` (10) |
| test_thinking.py, pure parts (split/strip, stream filter, ways of asking, provider retries through a proxy, analysis parsing, `Reasoning`) | `privacy/src/thinking.rs`, `core/src/model.rs`, `providers/src/openai_compat/tests.rs`, `privacy/src/analyzer/tests.rs` |
| test_thinking.py, gateway parts (answer and thinking apart, the server's own field, prefilled thinking, thinking taken back, whole answers, `show_thinking`, client `reasoning_effort`, dashboard switch, defaults, analysis never thinks, admin system prompt kept from the analysis model) | `api/tests/thinking_gateway.rs` (11) |
| test_complexity.py (3 gateway tests; rule tests are in privacy) | `api/tests/routing_gateway.rs` (3) |
| test_routing.py (`gateway_uses_routing_config_with_several_models`, `providers_without_api_keys_are_disabled`) | `api/tests/routing_gateway.rs` (2) |
| test_gateway.py (`unredactable_personal_data_is_refused_without_a_local_model`) | `api/tests/routing_gateway.rs` (1) |
| test_provider_temperature.py, test_analysis_fast_path.py | already in `providers/src/openai_compat/tests.rs`, `privacy/src/rules/mod.rs` (stage 3/4) |

New integration crate `veilgate-tests` (no Python counterpart): a real gateway on a real port (`AppState::new`, SQLite file in a temp dir, `axum::serve`) talking over HTTP to two wiremock servers that play the local and the cloud model, so nothing inside the gateway is faked.

| File | Tests | What it covers |
|---|---|---|
| `api_auth.rs` | 3 | gateway key, admin-made keys and revocation, account sessions |
| `api_openai.rs` | 5 | `/v1/models`, completion shape and headers, redaction round trip, upstream failure → 502 without echoing the upstream, validation |
| `gateway_flow.rs` | 6 | simple → local, complex → cloud with its own key and model, redaction before the cloud, cloud outage → local fallback, blocked injection, audit chain verifies |
| `streaming.rs` | 4 | chunks and `[DONE]`, placeholders split across chunks, upstream asked to stream, failure before the first chunk |
| `tools_mcp.rs` | 2 | MCP server registered over HTTP, agent calls its tool and the model gets the result, manual run, unreachable server refused |

Decisions and deviations:

- `test_providers_without_api_keys_are_disabled`: the Python test sets and unsets `GEMINI_API_KEY`. Changing the environment needs `unsafe` in Rust (forbidden here), so the "key present" half points the key at `PATH`, a variable that always exists, in a copy of the example file. The "absent" half runs only when `GEMINI_API_KEY` is not set on the machine.
- The usage record and audit entry of a request are written when the request ends, so the integration test polls for the audit count instead of reading once.
- The final stream chunk carries `veilgate.routing`, which lists redactions with their placeholders. The streaming test therefore checks the delta text, not the whole chunk, for leaked placeholders.

Not ported (and why):

- `test_thinking.py::test_the_diagnosis_command_shows_each_call_and_the_raw_answer`: `diagnose-analysis` in the Rust CLI omits the per-call raw trace (see stage 8), so there is nothing to assert on.
- `test_ner.py` Presidio tests: no Rust crate for Presidio (stage 3); the `ner` feature is an interface only.
- `test_google_preset` (route half) and the `/docs` CSP test: see stage 8.

Totals after stage 9: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` clean; `cargo test --workspace`: 455 passed, 0 failed, 1 ignored.

## Stage 10 — packaging and CI

- `Dockerfile`: dashboard (node 22, unchanged `frontend/`) → `cargo build --release --locked -p veilgate-cli` → `debian:bookworm-slim` with `ca-certificates` and `curl`; non-root user, `PORT=7126`, `STATIC_DIR=/app/frontend/dist`, `HEALTHCHECK` on `/health`, `ENTRYPOINT ["veilgate"] CMD ["serve"]`. The Python image's Presidio/spaCy build argument is gone (no NER engine in Rust). The image build was **not run here** (no Docker daemon in the session, and `frontend/` is not part of this tree); the release binary was run directly instead: `/health` answers, `secret.key` and the database are created.
- `docker-compose.yml`, `.env.example`: as in Python with port 7126 and the Presidio variables removed. Every other variable is read by `veilgate-config`; only `GATEWAY_HOST`, `GATEWAY_PORT` and `VEILGATE_IMAGE` are Docker-only.
- `.github/workflows/ci.yml`: `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`, `cargo deny`, and the dashboard build. `docker.yml`: as in Python, with the path filter pointed at Cargo files.
- `Cargo.toml`: `[profile.release]` with thin LTO and `strip`.
- `deny.toml`: `cargo deny check` passes with three reviewed advisory ignores, each with its reason in the file: RUSTSEC-2026-0459 (bundled SQLite below 3.54; needs write access to the data directory; `sqlx` 0.8 pins `libsqlite3-sys` 0.30, fixed in 0.39, which needs a newer sqlx) and RUSTSEC-2026-0543 / -0555 (`chrono` and `chrono-tz` unmaintained; `rmcp` needs `chrono` too). Revisit when sqlx moves to a patched SQLite.
