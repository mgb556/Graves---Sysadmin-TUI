# cliprototype manual

## purpose

`cliprototype` is a local terminal application for managing an authorized admin store on disk.
It does not implement remote execution or networking.

The application persists three local data sets:

- `data/admin_store/connections.tsv`
- `data/admin_store/scripts.tsv`
- `data/admin_store/listener.cfg`

It also uses these workspace directories:

- `operations/` for locally executable script files
- `data/admin_store/runs/` for captured execution logs

## usage

Run the TUI:

```powershell
cargo run
```

Print this manual:

```powershell
cargo run -- --manual
```

Initialize the local store files if they are missing:

```powershell
cargo run -- --init-store
```

## functionality

### dashboard

Shows high-level counts and current listener state.
Use it as a status overview and reminder of the active key bindings.

### connections

Stores local records for authorized endpoints or systems you want to track.
This screen is metadata-only: add, edit, and delete connection entries in the local store.

### scripts

Stores runnable local operations.
Each script record points to a file under `operations/`, and pressing `Enter` executes that file locally, updates run status metadata, and writes a log file under `data/admin_store/runs/`.

### listener

Stores listener configuration state in the local store.
This screen lets you toggle the saved listener state and set the saved port value by typing it directly.

## tui controls

Global controls:

- `Tab`, `Left`, `Right`: switch screens
- `Up`, `Down`: move selection
- `q`, `Esc`: quit when no modal is open

Connections and Scripts:

- `a`: create a record
- `e`: edit the selected record
- `d`: delete the selected record
- `Enter`: run the selected script on the Scripts screen

Listener:

- `t`: toggle listener state
- `p` or `Enter`: edit the listener port by typing a value

Modal editor:

- type directly into the active field
- `Tab`: move to next field
- `Shift+Tab`: move to previous field
- `Backspace`: delete one character
- `Enter` or `Ctrl+S`: save
- `Esc`: cancel

## data formats

### connections.tsv

Tab-separated with header:

```text
id	hostname	user	address	poll_interval	notes
```

### scripts.tsv

Tab-separated with header:

```text
name	language	relative_path	last_run	last_status	last_output	description
```

### listener.cfg

Key-value pairs:

```text
port=4444
state=offline
```

## notes

- New connection IDs default to one higher than the current maximum ID in the store.
- Listener port input is validated as an unsigned 16-bit integer.
- Empty store files are valid and expected on a fresh setup.
- Script paths must be relative to `operations/`; absolute paths are rejected.
- Supported runnable file types are `.ps1`, `.bat`, `.cmd`, `.exe`, `.com`, `.py`, and `.sh`.
