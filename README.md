# WinServerMonitor (Server Watcher)

A desktop app that watches a list of services, reports their health, and restarts any that are down.

The program is the Rust binary `server-watcher`. It reads the same JSON files as before.
`server_watcher.py`, `server_watcher_cli.py`, and `server_watcher_wsl.py` are the previous implementation.
On Windows, starting the GUI detaches it from its console so launching the app does not leave a
black terminal window open. CLI commands still use the console normally.

## Requirements

- Rust 1.95 or newer. `rust-toolchain.toml` pins 1.97, which rustup selects in this folder.
- Windows for the desktop window. The same crate also builds on Unix for the WSL-style CLI.
- Run it from this folder. Settings, logs, and exports follow the working directory.

## Quick start

```powershell
cd C:\AI_Server\Coding\WinServerMonitor
cargo run --release
```

No arguments opens the window. The binary is also the CLI:

```text
server-watcher check [--no-restart] [--gateway]
server-watcher run [--no-restart] [--gateway]
server-watcher list
server-watcher start <name>
server-watcher scan [--add]
server-watcher metrics [--watch SECONDS] [--gateway]
```

`check` exits 1 when any service is down. `run` repeats until Ctrl+C.
`check` and `run` restart down services unless you pass `--no-restart`.

## What it does

For each configured service, on its own interval:

1. Probe the TCP port on `host` (0.3s timeout for a local host, 1.5s for a remote one).
2. If a `url` is set, issue a `GET` and accept status `200-399` (2s timeout).
   An empty `url` means "port open is healthy".
3. Healthy: the row shows `running` when a process this watcher started is still alive, otherwise
   `up` (reachable, but the app did not start it). While the probe is in flight the row shows
   `checking`, and each row keeps the time of its last check.
4. If down, the row shows `stopped`, the reason (`port closed` or `HTTP fail`) is logged, `cmd` is
   launched hidden, the restart counter is incremented, and the settings are saved. Remote hosts
   are reported as down but never started — the app can only launch processes on this machine.

The window checks due services about once a second, and the restart counters are
persisted so they survive app restarts. Check Now ignores the intervals.

## Configuration

`server_watcher_settings.json` — an array of service objects:

```json
[
  {
    "name": "API Server",
    "host": "127.0.0.1",
    "port": 3000,
    "interval": 30,
    "url": "http://127.0.0.1:3000/health",
    "cmd": ["node", "server.js"],
    "cwd": "C:\\projects\\api",
    "restarts": 4,
    "auto_restart": true
  }
]
```

| Field | Meaning |
|-------|---------|
| `name` | Label shown in the main window (also the UI key) |
| `host` | Host to probe — `127.0.0.1` for local, any address/name for a remote site |
| `port` | TCP port to probe on `host` |
| `interval` | Seconds between checks for this service (min 1) |
| `url` | Optional health endpoint; blank = port-only check |
| `cmd` | Command to run when the service is down — first token is the call path |
| `cwd` | Working directory used when restarting; blank = the folder the app runs from |
| `restarts` | Cumulative restart count, maintained by the app |
| `auto_restart` | `false` = report DOWN but never start the service |

A corrupt or missing settings file falls back to the built-in default
(`python -m http.server 8080`, checked every 300s).

## UI

- **Main window** — the header shows current up/down counts and a **Down only** toggle. The service
  grid has **Name**, **Status**, **Last check**, **Port**, and action columns; its vertical scrollbar
  is always visible. Status labels are color-coded: `▶ running` (a process started by this watcher),
  `● up` (reachable), `◐ checking`, and `■ stopped`. Clicking a port opens its health URL, or
  `http://host:port/` when no URL is configured. **Start** is enabled only for a stopped local
  service; **Stop** is enabled for a reachable or watcher-started service. **Console** opens that
  service's output view. The bottom log pane shows recent events, with failures and starts highlighted.
- **Service output** — services start hidden (no console window), so each one appends its
  stdout and stderr to `service_logs/<name>_<port>.log`, shown in the **Console** window and
  refreshed once a second while it is open. The window follows the end of the file unless you
  scroll up, and carries its own `stop` button. This log is the only record of why a service
  died on startup: a hidden process has nowhere else to report an error. Each run starts clean —
  on a restart and once a day the file is rotated, so the console shows the current run and the
  previous content is kept as `.1` … `.5` (see **Logging**).
- **Check now** — immediately checks services, ignoring their intervals.
- **Settings** — select the **Services** or **Dashboard** tab at the top of the window.
  - **Services** — each service is shown in an editable card with Name, Host, Port, Interval,
    URL, Call path, Args, Working dir, and Auto restart fields. **Add Row** creates a blank
    service (host `127.0.0.1`, interval 60, auto restart on); **remove** deletes a card, and
    **Save** validates and writes the service list. Args are entered one argument per line; a
    line containing quotes is split using quote-aware parsing. The working directory is used
    when starting the command, including commands that refer to relative script paths.
  - **Dashboard** — configure Metrics URL, a masked Metrics token, Opacity (40–100%), Refresh
    (5–600 seconds), and tile order. A non-empty token is sent in the
    `Authorization: Bearer <token>` header. Enter a positive number to show a field at that
    position; blank or `0` hides it. Changes apply immediately and are written to
    `dashboard_settings.json` (the token is stored there in plain text). The `metrics` CLI
    command uses the same URL and token settings.
- **Scan** — finds local Python and Node processes listening on ports. **Rescan** refreshes the
  results; click a column heading to sort, and click it again to reverse the sort. Select rows
  and choose **Add Selected** to append them to the service list, or **Export CSV + JSON** to
  save the scan results.
- **Resources** — the Rust UI does not collect host RAM or a host process list. It does use
  GpuTaskMan as a dashboard fallback when the metrics endpoint is unavailable; see below.
- **Dashboard** — a frameless, always-on-top window that fetches the configured metrics endpoint
  (default `http://127.0.0.1:8080/metrics`) every 30 seconds. It displays the selected metrics
  as tiles, arranged in one to six columns to fit the window. Use **edit** to show `up` / `dn`
  controls for reordering; double-click a value to remove its tile. The `-` button minimizes the
  dashboard, and **refresh now** fetches immediately. The dashboard also shows service up/down
  counts and the last update or fetch status. Numeric endpoint metrics are tracked in
  `daily_extremes.json`; new daily maxima are written to the log. When the endpoint fetch fails,
  its tiles are cleared and the dashboard tries GpuTaskMan, showing only its GPU name, VRAM use,
  temperature, power, and top VRAM-using processes. If GpuTaskMan is also unavailable, no stale
  endpoint tiles are shown. GPU fallback uses wider, taller tiles so process details fit better.
  Set `gputaskman_exe` in `dashboard_settings.json` or use the
  `GPUTASKMAN_EXE` environment variable to select its executable; otherwise the standard
  `C:\AI_Server\Tools\gputaskman\gputaskman-0.3.4-windows-x64\gputaskman.exe` path is used.

  The Rust version exposes the 62 metrics fields listed below when the endpoint is available.

  Fields available in the picker:

  | Group | Fields |
  |-------|--------|
  | hardware | Speed, GPU load, VRAM, GPU temp, Power, PCIe rx, PCIe tx, PCIe gen, CPU, RAM, Disk read, Disk write |
  | engine | Model, Engine ver, Max context, Context used, KV type, KV resident, Expert slots, Expert cache, Arena, Pool workers, Images, Spec, MTP max, Lookup |
  | live | State, Queued, Phase, Prompt tokens, Prompt read, Prompt total, Generated, Max tokens, Elapsed, tok/s, tok/s mean, Prefill tok/s |
  | totals | Requests, Total prompt, Total reused, Total output, Hit rate, Prompt ms, Decode ms, Drafts, Requests kept |
  | conversation_cache | CC enabled, CC slots, CC parked, CC bytes, CC evictions, CC parks, CC restores, CC requests, CC reused, CC hit rate |
  | hardware_static | GPU, CPU model, Cores, Threads, GPU count |
- **Export Config** — writes the current services to `config_export.csv` and
  `config_export.json` (columns include the call path). The Scan dialog has the same for its results
  (`scan_export.csv` / `scan_export.json`). CSV is written with a UTF-8 BOM so
  Excel reads it correctly; fields containing commas are quoted. Each export
  overwrites the previous file.
- **Open Log** — opens `server_watcher.log` in the default editor.

## Logging

Every restart, settings save, dashboard change, new daily max, daily rollover and browser open is
written to both the in-window log pane and `server_watcher.log`.

Rotation covers the watcher log and every service log: once a file passes 1 MB it is renamed to
`.1`, the old `.1` to `.2`, and so on, so at most five previous copies are kept. Rotation is also
forced regardless of size, which is how the console resets:

- on restart — each service log is rotated before the new run writes to it, so the console shows
  the current run and the previous run is kept as `.1`;
- daily — on the first loop of a new date, the watcher log and every service log are rotated, and
  the log gets a line such as `[14:02:11] daily log rollover (7 file(s) rotated)`.

A line such as `=== 2026-10-19 13:23:40 start (cwd ...)` still marks each new run inside the
current file.

## Known limitations

- A service that exits immediately is relaunched on every interval — there is no
  backoff, max-restart cap, or grace period for slow-to-bind ports, so duplicate
  instances can accumulate.
- Network checks run on background threads. A slow endpoint does not freeze the window.
- Rows are keyed by `name host:port`, so the same name on a different port is a separate row;
  renaming a service (or changing its host/port in Settings) drops its status and last-check time,
  which start again from `checking` / `never`.
- Settings stores the call path separately from the arguments, one argument per line.
  A line that contains a quote is split with quote rules; any other line is a single argument.
- Settings and log paths are relative to the working directory, not the script folder.
