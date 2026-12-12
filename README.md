# ezstat

A tiny blocking client for **[EzStat](https://ezstat.dev/?ref=crates)**, a simple hosted metrics API that is drop-in StatHat compatible.

```toml
[dependencies]
ezstat = "0.1.0"
```
Or add it from the command line: `cargo add ezstat`. It is published on [crates.io](https://crates.io/crates/ezstat). To use the latest `main` instead: `cargo add --git https://github.com/clira-dev/ezstat-rs`.

```rust
let ez = ezstat::EzStat::new(std::env::var("EZSTAT_API_KEY")?);
ez.count("signups", 1)?;                 // stat is created on first write
ez.value("checkout latency ms", 142.0)?;
ez.batch(&[
    ezstat::BatchItem::count("a", 1),
    ezstat::BatchItem::value("b", 1.6).with_t(1_700_000_000).with_ikey("id-1"),
])?;
let stats_json = ez.list_stats()?;
```
- Single writes use the StatHat-compatible form `POST https://api.ezstat.dev/ez`. `batch` sends JSON `{"ezkey","data":[{stat, count|value, t?, ikey?}]}`. A batch is all-or-nothing.
- By default a rejected write still returns HTTP 200 with `{status:"error", msg:"..."}` (for example past the datapoint quota). The client treats that as a failure and returns `Error::Rejected` with the `msg`. Call `.with_strict(true)` to send `X-EzStat-Strict: 1`, which turns those rejections into real HTTP errors (429 when the datapoint quota is exceeded).
- There is no alerts API in this client. Manage alerts in the dashboard, or through the MCP server (MCP is on every plan, within plan limits).
- Reads use the v1 API with a Bearer key. v1 error bodies are `{error: string}`.
- Stat names: up to 128 characters of letters, numbers, spaces, `.`, `_` and `-` (checked before sending).
- AI agents: MCP is on every plan, within plan limits — `npx ezstat-mcp-server` or https://mcp.ezstat.dev.

Plans: Free $0 (no card, limited free spots; 10 stats, 300k datapoints/month, 30-day retention), Indie $19, Pro $49, Scale $99 a month. Docs: https://ezstat.dev/docs · MIT licensed.
