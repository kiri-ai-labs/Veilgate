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
Set up models on the dashboard's **Models** page. Data lives in the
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
veilgate check-routing [--limit N]
veilgate diagnose-analysis <message>... [--no-system-prompt] [--always-ask]
```

## Configuration

All settings are environment variables; see `.env.example` for the common ones
(Docker compose passes `.env` in). Several providers and routing rules:
`ROUTING_CONFIG=routing.yaml` (see `routing.example.yaml`).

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
```

CI runs the same checks plus `cargo deny` and the dashboard build.
Name detection (NER) is behind the `ner` feature of `veilgate-privacy` and is
an interface only: there is no Presidio for Rust.

## License

See `LICENSE`.
