# Veilgate AI Gateway (Rust)

A privacy-first LLM gateway. Personal data is redacted before a request leaves
for a cloud model and restored in the answer; simple requests stay on a local
model, hard ones go to the cloud; every request is audited in a hash chain.

It exposes an OpenAI-compatible HTTP API, stores accounts, usage and the audit
chain in SQLite, routes with `routing.yaml`, and keeps provider keys encrypted
(`enc:v1:` + `secret.key`).

## Quick start

### Docker

The image compiles the dashboard in `frontend/` (a Dioxus app built to
WebAssembly) and serves it from the gateway's port.

```bash
cp .env.example .env        # optional
docker compose up -d --build
```

Open <http://localhost:7126>. The first account becomes the administrator.
Set up models under **Admin → Models** in the dashboard: any number of local and
cloud ones. The first model of a side is its default, and the next one steps in
as soon as it cannot answer. What is kept on your server is never sent to a cloud
model instead. Sign-in with Google or another OpenID provider is under
**Admin → Sign-in**. Data lives in the
`veilgate-data` volume (`veilgate.db` and `secret.key`; back them up together).

### From source

```bash
cargo run --release -p veilgate-cli -- serve      # HOST/PORT, default 0.0.0.0:7126
```

Point any OpenAI client at it:

```python
from openai import OpenAI
client = OpenAI(base_url="http://localhost:7126/v1", api_key="your-gateway-key")
client.chat.completions.create(model="veilgate-auto", messages=[{"role": "user", "content": "hi"}])
```

## Command line

```
veilgate serve
veilgate list-users
veilgate reset-password <username> [--password <new>]
veilgate make-admin <username>
veilgate diagnose-analysis <message>... [--no-system-prompt] [--always-ask]
veilgate evaluate [--iterations N]
```

## Configuration

All settings are environment variables; see `.env.example` for the common ones
(Docker compose passes `.env` in). Configure provider defaults and measured Auto
profiles with `ROUTING_CONFIG=routing.yaml` (see `routing.example.yaml`).
Auto uses the local default when no measured profile qualifies. With
"Learn from answers" on the Models page (`measured_auto.learn` in a routing file)
the profiles are measured from the chats themselves: ratings, answers that were
asked for again, broke off or were kept, by model and kind of task. Auto may then use
the cloud, with masked text, for tasks the local models did badly at. Ratings count in
full for whoever gave them; nobody decides alone for the others. Provider selection
and privacy settings apply to manual and automatic requests. See
[the benchmark and profile format](benchmarks/README.md).

To opt in to per-request local escalation, set
`AUTO_ESCALATION_LOCAL_MODEL` to a distinct model ID or alias from a configured
local provider. For eligible Auto text requests, the default local model runs
a short preflight before generation. A clear inability to answer or a complex
task with a likely defect routes to the stronger local model. Once a signed-in
user or API-key caller rates that completed answer positively, the same input
and configuration can reuse the choice for seven days. A newer negative
rating causes a new preflight. This feature uses local models only and needs
the usage database to remember choices across restarts.

For existing routing files, remove `rules` and `measured_auto.strategy`.
Use `veilgate-auto` for automatic OpenAI model selection and
`provider_selection` for the native chat API.

## Layout

| Crate | Role |
|---|---|
| `veilgate-core` | shared types and errors |
| `veilgate-config` | settings and routing config |
| `veilgate-privacy` | PII detection, redaction, injection and output guards |
| `veilgate-providers` | OpenAI-compatible provider client (retries, thinking) |
| `veilgate-routing` | rule engine, circuit breaker, fallback |
| `veilgate-tools` | HTTP tools, MCP client, agent loop |
| `veilgate-store` | SQLite store, encryption, audit chain |
| `veilgate-services` | the gateway service, auth, budgets, pricing, OIDC |
| `veilgate-api` | axum routes and middleware |
| `veilgate-cli` | the `veilgate` binary |
| `veilgate-tests` | end-to-end tests against mock model servers |

## Development

To build the dashboard by hand (needs the `wasm32-unknown-unknown` target and
`wasm-bindgen-cli` 0.2.130), run `frontend/build.sh`; the output is
`frontend/dist`, which `STATIC_DIR` points at.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --manifest-path frontend/Cargo.toml
```

CI runs the same checks plus `cargo deny` and the dashboard build.
Name detection (NER) is behind the `ner` feature of `veilgate-privacy` and is
an interface only: there is no Presidio for Rust.

## License

See `LICENSE`.
