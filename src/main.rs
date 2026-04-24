use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Margin, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, Tabs, Wrap,
};
use ratatui::{Frame, Terminal};

fn main() {
    if let Err(error) = run() {
        eprintln!("fatal error: {error}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let data_dir = PathBuf::from("data").join("admin_store");
    let args = std::env::args().collect::<Vec<_>>();
    let backend = LocalAdminBackend::open(&data_dir)?;
    if args.iter().any(|arg| arg == "--manual" || arg == "manual") {
        println!("{}", include_str!("../MANUAL.md"));
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--init-store") {
        backend.load()?;
        println!("initialized local admin store at {}", data_dir.display());
        return Ok(());
    }
    let data = backend.load()?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let terminal = Terminal::new(ratatui::backend::CrosstermBackend::new(stdout))?;
    let result = App::new(backend, data).run(terminal);
    restore_terminal()?;
    result
}

fn restore_terminal() -> io::Result<()> {
    disable_raw_mode()?;
    execute!(io::stdout(), LeaveAlternateScreen)?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Screen {
    Dashboard,
    Connections,
    Scripts,
    Listener,
}

impl Screen {
    const ALL: [Screen; 4] = [
        Screen::Dashboard,
        Screen::Connections,
        Screen::Scripts,
        Screen::Listener,
    ];

    fn title(self) -> &'static str {
        match self {
            Screen::Dashboard => "Dashboard",
            Screen::Connections => "Active Connections",
            Screen::Scripts => "Scripts",
            Screen::Listener => "Listener",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ListenerState {
    Online,
    Offline,
}

impl ListenerState {
    fn label(self) -> &'static str {
        match self {
            ListenerState::Online => "online",
            ListenerState::Offline => "offline",
        }
    }

    fn from_str(value: &str) -> Self {
        match value.trim() {
            "online" => ListenerState::Online,
            _ => ListenerState::Offline,
        }
    }
}

#[derive(Clone, Debug)]
struct Connection {
    id: u32,
    hostname: String,
    user: String,
    address: String,
    poll_interval: String,
    notes: String,
}

#[derive(Clone, Debug)]
struct Script {
    name: String,
    description: String,
    language: String,
    relative_path: String,
    last_run: String,
    last_status: String,
    last_output: String,
}

#[derive(Clone, Debug)]
struct AdminData {
    connections: Vec<Connection>,
    scripts: Vec<Script>,
    listener_port: u16,
    listener_state: ListenerState,
}

#[derive(Debug)]
struct LocalAdminBackend {
    root: PathBuf,
    operations_root: PathBuf,
    runs_root: PathBuf,
}

impl LocalAdminBackend {
    fn open(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let operations_root = PathBuf::from("operations");
        let runs_root = root.join("runs");
        fs::create_dir_all(&operations_root)?;
        fs::create_dir_all(&runs_root)?;
        let backend = Self {
            root: root.to_path_buf(),
            operations_root,
            runs_root,
        };
        backend.bootstrap_if_missing()?;
        Ok(backend)
    }

    fn load(&self) -> io::Result<AdminData> {
        Ok(AdminData {
            connections: self.load_connections()?,
            scripts: self.load_scripts()?,
            ..self.load_listener()?
        })
    }

    fn add_connection(&self, data: &mut AdminData, connection: Connection) -> io::Result<()> {
        data.connections.push(connection);
        self.save_connections(&data.connections)
    }

    fn update_connection(
        &self,
        data: &mut AdminData,
        index: usize,
        connection: Connection,
    ) -> io::Result<()> {
        if index >= data.connections.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "connection index out of bounds",
            ));
        }
        data.connections[index] = connection;
        self.save_connections(&data.connections)
    }

    fn delete_connection(&self, data: &mut AdminData, index: usize) -> io::Result<Option<String>> {
        if index >= data.connections.len() {
            return Ok(None);
        }
        let removed = data.connections.remove(index);
        self.save_connections(&data.connections)?;
        Ok(Some(format!(
            "Deleted connection {} ({})",
            removed.id, removed.hostname
        )))
    }

    fn add_script(&self, data: &mut AdminData, script: Script) -> io::Result<()> {
        data.scripts.push(script);
        self.save_scripts(&data.scripts)
    }

    fn update_script(&self, data: &mut AdminData, index: usize, script: Script) -> io::Result<()> {
        if index >= data.scripts.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "script index out of bounds",
            ));
        }
        data.scripts[index] = script;
        self.save_scripts(&data.scripts)
    }

    fn delete_script(&self, data: &mut AdminData, index: usize) -> io::Result<Option<String>> {
        if index >= data.scripts.len() {
            return Ok(None);
        }
        let removed = data.scripts.remove(index);
        self.save_scripts(&data.scripts)?;
        Ok(Some(format!("Deleted script {}", removed.name)))
    }

    fn run_script(&self, data: &mut AdminData, index: usize) -> io::Result<Option<String>> {
        let Some(script) = data.scripts.get_mut(index) else {
            return Ok(None);
        };

        let resolved_path = self.resolve_operation_path(&script.relative_path)?;
        let timestamp = current_timestamp_label();
        let output = run_local_operation(&resolved_path)?;
        let exit_code = output
            .status
            .code()
            .map(|code| code.to_string())
            .unwrap_or_else(|| "terminated".to_string());
        let status_label = if output.status.success() {
            "success".to_string()
        } else {
            format!("exit {exit_code}")
        };
        let log_filename = format!("{}-{timestamp}.log", slugify(&script.name));
        let log_path = self.runs_root.join(log_filename);
        fs::write(
            &log_path,
            format_execution_log(&resolved_path, &timestamp, &status_label, &output),
        )?;

        script.last_run = timestamp;
        script.last_status = status_label.clone();
        script.last_output = log_path.display().to_string();
        let script_name = script.name.clone();
        let scripts_snapshot = data.scripts.clone();
        self.save_scripts(&scripts_snapshot)?;
        Ok(Some(format!(
            "Executed {} from {} with status {}.",
            script_name,
            resolved_path.display(),
            status_label
        )))
    }

    fn toggle_listener(&self, data: &mut AdminData) -> io::Result<String> {
        data.listener_state = match data.listener_state {
            ListenerState::Online => ListenerState::Offline,
            ListenerState::Offline => ListenerState::Online,
        };
        self.save_listener(data.listener_port, data.listener_state)?;
        Ok(format!(
            "Listener is now {} on port {}.",
            data.listener_state.label(),
            data.listener_port
        ))
    }

    fn set_listener_port(&self, data: &mut AdminData, port: u16) -> io::Result<String> {
        data.listener_port = port;
        self.save_listener(data.listener_port, data.listener_state)?;
        Ok(format!("Listener port changed to {}.", data.listener_port))
    }

    fn bootstrap_if_missing(&self) -> io::Result<()> {
        if !self.connections_path().exists() {
            self.save_connections(&[])?;
        }

        if !self.scripts_path().exists() {
            self.save_scripts(&[])?;
        }

        if !self.listener_path().exists() {
            self.save_listener(4444, ListenerState::Offline)?;
        }

        Ok(())
    }

    fn load_connections(&self) -> io::Result<Vec<Connection>> {
        let text = fs::read_to_string(self.connections_path())?;
        let mut connections = Vec::new();

        for line in text.lines().skip(1).filter(|line| !line.trim().is_empty()) {
            let columns = split_row(line, 6)?;
            connections.push(Connection {
                id: parse_u32(columns[0], "connection id")?,
                hostname: columns[1].to_string(),
                user: columns[2].to_string(),
                address: columns[3].to_string(),
                poll_interval: columns[4].to_string(),
                notes: columns[5].to_string(),
            });
        }

        Ok(connections)
    }

    fn save_connections(&self, connections: &[Connection]) -> io::Result<()> {
        let mut body = String::from("id\thostname\tuser\taddress\tpoll_interval\tnotes\n");
        for connection in connections {
            body.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\n",
                connection.id,
                sanitize_field(&connection.hostname),
                sanitize_field(&connection.user),
                sanitize_field(&connection.address),
                sanitize_field(&connection.poll_interval),
                sanitize_field(&connection.notes),
            ));
        }
        fs::write(self.connections_path(), body)
    }

    fn load_scripts(&self) -> io::Result<Vec<Script>> {
        let text = fs::read_to_string(self.scripts_path())?;
        let mut scripts = Vec::new();

        for line in text.lines().skip(1).filter(|line| !line.trim().is_empty()) {
            let columns = line.split('\t').collect::<Vec<_>>();
            match columns.len() {
                7 => scripts.push(Script {
                    name: columns[0].to_string(),
                    language: columns[1].to_string(),
                    relative_path: columns[2].to_string(),
                    last_run: columns[3].to_string(),
                    last_status: columns[4].to_string(),
                    last_output: columns[5].to_string(),
                    description: columns[6].to_string(),
                }),
                4 => scripts.push(Script {
                    name: columns[0].to_string(),
                    language: columns[1].to_string(),
                    relative_path: String::new(),
                    last_run: columns[2].to_string(),
                    last_status: "not configured".to_string(),
                    last_output: String::new(),
                    description: columns[3].to_string(),
                }),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("expected 4 or 7 columns, found {}", columns.len()),
                    ));
                }
            }
        }

        Ok(scripts)
    }

    fn save_scripts(&self, scripts: &[Script]) -> io::Result<()> {
        let mut body =
            String::from("name\tlanguage\trelative_path\tlast_run\tlast_status\tlast_output\tdescription\n");
        for script in scripts {
            body.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                sanitize_field(&script.name),
                sanitize_field(&script.language),
                sanitize_field(&script.relative_path),
                sanitize_field(&script.last_run),
                sanitize_field(&script.last_status),
                sanitize_field(&script.last_output),
                sanitize_field(&script.description),
            ));
        }
        fs::write(self.scripts_path(), body)
    }

    fn load_listener(&self) -> io::Result<AdminData> {
        let text = fs::read_to_string(self.listener_path())?;
        let mut port = 4444;
        let mut state = ListenerState::Offline;

        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };

            match key.trim() {
                "port" => port = parse_u16(value.trim(), "listener port")?,
                "state" => state = ListenerState::from_str(value.trim()),
                _ => {}
            }
        }

        Ok(AdminData {
            connections: Vec::new(),
            scripts: Vec::new(),
            listener_port: port,
            listener_state: state,
        })
    }

    fn save_listener(&self, port: u16, state: ListenerState) -> io::Result<()> {
        let body = format!("port={port}\nstate={}\n", state.label());
        fs::write(self.listener_path(), body)
    }

    fn connections_path(&self) -> PathBuf {
        self.root.join("connections.tsv")
    }

    fn scripts_path(&self) -> PathBuf {
        self.root.join("scripts.tsv")
    }

    fn listener_path(&self) -> PathBuf {
        self.root.join("listener.cfg")
    }

    fn resolve_operation_path(&self, relative_path: &str) -> io::Result<PathBuf> {
        let relative_path = relative_path.trim();
        if relative_path.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "script path is required",
            ));
        }

        let candidate = Path::new(relative_path);
        if candidate.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "script path must be relative to operations/",
            ));
        }

        let full_path = self.operations_root.join(candidate);
        if !full_path.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("operation not found: {}", full_path.display()),
            ));
        }

        let canonical_root = fs::canonicalize(&self.operations_root)?;
        let canonical_path = fs::canonicalize(full_path)?;
        if !canonical_path.starts_with(&canonical_root) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "script path must stay inside operations/",
            ));
        }

        Ok(canonical_path)
    }
}

#[derive(Clone, Debug)]
struct InputState {
    title: String,
    fields: Vec<InputField>,
    active_index: usize,
}

#[derive(Clone, Debug)]
struct InputField {
    label: String,
    value: String,
}

impl InputState {
    fn new<T: Into<String>>(title: T, fields: Vec<(&str, String)>) -> Self {
        Self {
            title: title.into(),
            fields: fields
                .into_iter()
                .map(|(label, value)| InputField {
                    label: label.to_string(),
                    value,
                })
                .collect(),
            active_index: 0,
        }
    }

    fn active_field_mut(&mut self) -> Option<&mut InputField> {
        self.fields.get_mut(self.active_index)
    }

    fn next_field(&mut self) {
        if !self.fields.is_empty() {
            self.active_index = (self.active_index + 1) % self.fields.len();
        }
    }

    fn previous_field(&mut self) {
        if !self.fields.is_empty() {
            self.active_index = if self.active_index == 0 {
                self.fields.len() - 1
            } else {
                self.active_index - 1
            };
        }
    }
}

#[derive(Clone, Debug)]
enum Modal {
    ConnectionCreate(InputState),
    ConnectionEdit { index: usize, form: InputState },
    ScriptCreate(InputState),
    ScriptEdit { index: usize, form: InputState },
    ListenerPort(InputState),
}

impl Modal {
    fn form(&self) -> &InputState {
        match self {
            Modal::ConnectionCreate(form) => form,
            Modal::ConnectionEdit { form, .. } => form,
            Modal::ScriptCreate(form) => form,
            Modal::ScriptEdit { form, .. } => form,
            Modal::ListenerPort(form) => form,
        }
    }

    fn form_mut(&mut self) -> &mut InputState {
        match self {
            Modal::ConnectionCreate(form) => form,
            Modal::ConnectionEdit { form, .. } => form,
            Modal::ScriptCreate(form) => form,
            Modal::ScriptEdit { form, .. } => form,
            Modal::ListenerPort(form) => form,
        }
    }
}

#[derive(Debug)]
struct App {
    backend: LocalAdminBackend,
    data: AdminData,
    active_screen: Screen,
    nav_index: usize,
    connection_index: usize,
    script_index: usize,
    status_message: String,
    should_quit: bool,
    modal: Option<Modal>,
}

impl App {
    fn new(backend: LocalAdminBackend, data: AdminData) -> Self {
        Self {
            backend,
            data,
            active_screen: Screen::Dashboard,
            nav_index: 0,
            connection_index: 0,
            script_index: 0,
            status_message: "Ready. Local store loaded from data/admin_store.".to_string(),
            should_quit: false,
            modal: None,
        }
    }

    fn run(
        mut self,
        mut terminal: Terminal<ratatui::backend::CrosstermBackend<io::Stdout>>,
    ) -> io::Result<()> {
        while !self.should_quit {
            terminal.draw(|frame| self.render(frame))?;

            if event::poll(Duration::from_millis(200))? {
                let Event::Key(key) = event::read()? else {
                    continue;
                };

                if key.kind == KeyEventKind::Press {
                    self.handle_key(key.code, key.modifiers);
                }
            }
        }

        Ok(())
    }

    fn handle_key(&mut self, key: KeyCode, modifiers: KeyModifiers) {
        if self.modal.is_some() {
            self.handle_modal_key(key, modifiers);
            return;
        }

        match key {
            KeyCode::Char('q') | KeyCode::Esc => self.should_quit = true,
            KeyCode::Tab | KeyCode::Right => self.next_screen(),
            KeyCode::BackTab | KeyCode::Left => self.previous_screen(),
            KeyCode::Char('1') => self.set_screen(Screen::Dashboard),
            KeyCode::Char('2') => self.set_screen(Screen::Connections),
            KeyCode::Char('3') => self.set_screen(Screen::Scripts),
            KeyCode::Char('4') => self.set_screen(Screen::Listener),
            KeyCode::Down => self.move_selection(1),
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Enter => self.activate_selection(),
            KeyCode::Char('a') => self.start_create(),
            KeyCode::Char('e') => self.start_edit(),
            KeyCode::Char('d') => self.delete_selected(),
            KeyCode::Char('t') if self.active_screen == Screen::Listener => self.toggle_listener(),
            KeyCode::Char('p') if self.active_screen == Screen::Listener => {
                self.start_listener_port_edit();
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyCode, modifiers: KeyModifiers) {
        match key {
            KeyCode::Esc => {
                self.modal = None;
                self.status_message = "Editor cancelled.".to_string();
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(modal) = &mut self.modal {
                    modal.form_mut().next_field();
                }
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(modal) = &mut self.modal {
                    modal.form_mut().previous_field();
                }
            }
            KeyCode::Backspace => {
                if let Some(modal) = &mut self.modal {
                    if let Some(field) = modal.form_mut().active_field_mut() {
                        field.value.pop();
                    }
                }
            }
            KeyCode::Char('s') if modifiers.contains(KeyModifiers::CONTROL) => {
                self.submit_modal();
            }
            KeyCode::Enter => {
                self.submit_modal();
            }
            KeyCode::Char(c) => {
                if let Some(modal) = &mut self.modal {
                    if let Some(field) = modal.form_mut().active_field_mut() {
                        field.value.push(c);
                    }
                }
            }
            _ => {}
        }
    }

    fn submit_modal(&mut self) {
        let Some(modal) = self.modal.clone() else {
            return;
        };

        let result = match modal {
            Modal::ConnectionCreate(form) => self.submit_connection_create(form),
            Modal::ConnectionEdit { index, form } => self.submit_connection_edit(index, form),
            Modal::ScriptCreate(form) => self.submit_script_create(form),
            Modal::ScriptEdit { index, form } => self.submit_script_edit(index, form),
            Modal::ListenerPort(form) => self.submit_listener_port(form),
        };

        match result {
            Ok(message) => {
                self.modal = None;
                self.status_message = message;
            }
            Err(error) => {
                self.status_message = error;
            }
        }
    }

    fn submit_connection_create(&mut self, form: InputState) -> Result<String, String> {
        let connection = parse_connection_form(&form)?;
        let summary = format!("Added connection {} ({})", connection.id, connection.hostname);
        self.backend
            .add_connection(&mut self.data, connection)
            .map_err(|error| error.to_string())?;
        self.connection_index = self.data.connections.len().saturating_sub(1);
        Ok(summary)
    }

    fn submit_connection_edit(&mut self, index: usize, form: InputState) -> Result<String, String> {
        let connection = parse_connection_form(&form)?;
        let summary = format!("Updated connection {} ({})", connection.id, connection.hostname);
        self.backend
            .update_connection(&mut self.data, index, connection)
            .map_err(|error| error.to_string())?;
        self.connection_index = index.min(self.data.connections.len().saturating_sub(1));
        Ok(summary)
    }

    fn submit_script_create(&mut self, form: InputState) -> Result<String, String> {
        let script = parse_script_form(&form)?;
        let summary = format!("Added script {}", script.name);
        self.backend
            .add_script(&mut self.data, script)
            .map_err(|error| error.to_string())?;
        self.script_index = self.data.scripts.len().saturating_sub(1);
        Ok(summary)
    }

    fn submit_script_edit(&mut self, index: usize, form: InputState) -> Result<String, String> {
        let existing = self
            .data
            .scripts
            .get(index)
            .cloned()
            .ok_or_else(|| "script index out of bounds".to_string())?;
        let mut script = parse_script_form(&form)?;
        script.last_run = existing.last_run;
        script.last_status = existing.last_status;
        script.last_output = existing.last_output;
        let summary = format!("Updated script {}", script.name);
        self.backend
            .update_script(&mut self.data, index, script)
            .map_err(|error| error.to_string())?;
        self.script_index = index.min(self.data.scripts.len().saturating_sub(1));
        Ok(summary)
    }

    fn submit_listener_port(&mut self, form: InputState) -> Result<String, String> {
        let value = form
            .fields
            .first()
            .map(|field| field.value.trim())
            .unwrap_or_default();
        let port = parse_u16(value, "listener port").map_err(|error| error.to_string())?;
        self.backend
            .set_listener_port(&mut self.data, port)
            .map_err(|error| error.to_string())
    }

    fn set_screen(&mut self, screen: Screen) {
        self.active_screen = screen;
        self.nav_index = Screen::ALL
            .iter()
            .position(|candidate| *candidate == screen)
            .unwrap_or(0);
        self.status_message = format!("Switched to {}.", screen.title());
    }

    fn next_screen(&mut self) {
        self.nav_index = (self.nav_index + 1) % Screen::ALL.len();
        self.active_screen = Screen::ALL[self.nav_index];
        self.status_message = format!("Switched to {}.", self.active_screen.title());
    }

    fn previous_screen(&mut self) {
        self.nav_index = if self.nav_index == 0 {
            Screen::ALL.len() - 1
        } else {
            self.nav_index - 1
        };
        self.active_screen = Screen::ALL[self.nav_index];
        self.status_message = format!("Switched to {}.", self.active_screen.title());
    }

    fn move_selection(&mut self, delta: isize) {
        match self.active_screen {
            Screen::Connections => {
                self.connection_index =
                    move_index(self.connection_index, self.data.connections.len(), delta);
                if let Some(connection) = self.data.connections.get(self.connection_index) {
                    self.status_message = format!(
                        "Selected connection {} ({})",
                        connection.id, connection.hostname
                    );
                }
            }
            Screen::Scripts => {
                self.script_index = move_index(self.script_index, self.data.scripts.len(), delta);
                if let Some(script) = self.data.scripts.get(self.script_index) {
                    self.status_message = format!("Selected script {}", script.name);
                }
            }
            _ => {}
        }
    }

    fn activate_selection(&mut self) {
        match self.active_screen {
            Screen::Dashboard => {
                self.status_message =
                    "Dashboard selected. Choose a screen with Tab or number keys.".to_string();
            }
            Screen::Connections => {
                if let Some(connection) = self.data.connections.get(self.connection_index) {
                    self.status_message = format!(
                        "Opened connection {} for host {}.",
                        connection.id, connection.hostname
                    );
                }
            }
            Screen::Scripts => match self.backend.run_script(&mut self.data, self.script_index) {
                Ok(Some(message)) => self.status_message = message,
                Ok(None) => self.status_message = "No script selected.".to_string(),
                Err(error) => self.status_message = format!("Failed to run script: {error}"),
            },
            Screen::Listener => self.start_listener_port_edit(),
        }
    }

    fn start_create(&mut self) {
        match self.active_screen {
            Screen::Connections => {
                let next_id = self
                    .data
                    .connections
                    .iter()
                    .map(|item| item.id)
                    .max()
                    .unwrap_or(1000)
                    + 1;
                self.modal = Some(Modal::ConnectionCreate(connection_form(None, next_id)));
                self.status_message = "Creating connection. Enter saves, Esc cancels.".to_string();
            }
            Screen::Scripts => {
                self.modal = Some(Modal::ScriptCreate(script_form(None)));
                self.status_message = "Creating script. Enter saves, Esc cancels.".to_string();
            }
            _ => {
                self.status_message = "Create is available on Connections and Scripts.".to_string();
            }
        }
    }

    fn start_edit(&mut self) {
        match self.active_screen {
            Screen::Connections => {
                if let Some(connection) = self.data.connections.get(self.connection_index).cloned() {
                    self.modal = Some(Modal::ConnectionEdit {
                        index: self.connection_index,
                        form: connection_form(Some(&connection), connection.id),
                    });
                    self.status_message = "Editing connection. Enter saves, Esc cancels.".to_string();
                } else {
                    self.status_message = "No connection selected.".to_string();
                }
            }
            Screen::Scripts => {
                if let Some(script) = self.data.scripts.get(self.script_index).cloned() {
                    self.modal = Some(Modal::ScriptEdit {
                        index: self.script_index,
                        form: script_form(Some(&script)),
                    });
                    self.status_message = "Editing script. Enter saves, Esc cancels.".to_string();
                } else {
                    self.status_message = "No script selected.".to_string();
                }
            }
            Screen::Listener => self.start_listener_port_edit(),
            Screen::Dashboard => {
                self.status_message = "Edit is available on Connections, Scripts, and Listener."
                    .to_string();
            }
        }
    }

    fn start_listener_port_edit(&mut self) {
        self.modal = Some(Modal::ListenerPort(InputState::new(
            "Edit Listener Port",
            vec![("port", self.data.listener_port.to_string())],
        )));
        self.status_message = "Editing listener port. Type a number and press Enter.".to_string();
    }

    fn delete_selected(&mut self) {
        match self.active_screen {
            Screen::Connections => match self
                .backend
                .delete_connection(&mut self.data, self.connection_index)
            {
                Ok(Some(message)) => {
                    self.connection_index =
                        clamp_index(self.connection_index, self.data.connections.len());
                    self.status_message = message;
                }
                Ok(None) => self.status_message = "No connection selected.".to_string(),
                Err(error) => self.status_message = format!("Delete failed: {error}"),
            },
            Screen::Scripts => match self.backend.delete_script(&mut self.data, self.script_index) {
                Ok(Some(message)) => {
                    self.script_index = clamp_index(self.script_index, self.data.scripts.len());
                    self.status_message = message;
                }
                Ok(None) => self.status_message = "No script selected.".to_string(),
                Err(error) => self.status_message = format!("Delete failed: {error}"),
            },
            _ => {
                self.status_message = "Delete is available on Connections and Scripts.".to_string();
            }
        }
    }

    fn toggle_listener(&mut self) {
        match self.backend.toggle_listener(&mut self.data) {
            Ok(message) => self.status_message = message,
            Err(error) => self.status_message = format!("Failed to update listener: {error}"),
        }
    }

    fn render(&self, frame: &mut Frame<'_>) {
        let area = frame.area();
        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Min(12),
                Constraint::Length(3),
            ])
            .split(area);

        self.render_header(frame, sections[0]);
        self.render_body(frame, sections[1]);
        self.render_footer(frame, sections[2]);

        if let Some(modal) = &self.modal {
            self.render_modal(frame, modal);
        }
    }

    fn render_header(&self, frame: &mut Frame<'_>, area: Rect) {
        let titles = Screen::ALL
            .iter()
            .map(|screen| Line::from(screen.title()))
            .collect::<Vec<_>>();
        let tabs = Tabs::new(titles)
            .block(
                Block::default()
                    .title(" CLIPROTOTYPE :: Rust Remote Ops CLI ")
                    .borders(Borders::ALL),
            )
            .select(self.nav_index)
            .style(Style::default().fg(Color::Gray))
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );
        frame.render_widget(tabs, area);
    }

    fn render_body(&self, frame: &mut Frame<'_>, area: Rect) {
        match self.active_screen {
            Screen::Dashboard => self.render_dashboard(frame, area),
            Screen::Connections => self.render_connections(frame, area),
            Screen::Scripts => self.render_scripts(frame, area),
            Screen::Listener => self.render_listener(frame, area),
        }
    }

    fn render_dashboard(&self, frame: &mut Frame<'_>, area: Rect) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(7),
                Constraint::Length(8),
                Constraint::Min(7),
            ])
            .split(area);

        let metrics = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(33),
                Constraint::Percentage(34),
                Constraint::Percentage(33),
            ])
            .split(rows[0]);

        let cards = [
            (
                "Agents",
                self.data.connections.len().to_string(),
                "Registered endpoints",
            ),
            (
                "Scripts",
                self.data.scripts.len().to_string(),
                "Automation entries",
            ),
            (
                "Listener",
                format!(
                    "{}:{}",
                    self.data.listener_state.label(),
                    self.data.listener_port
                ),
                "Current status",
            ),
        ];

        for (index, area) in metrics.iter().enumerate() {
            let card = Paragraph::new(vec![
                Line::from(cards[index].1.clone()),
                Line::from(Span::styled(
                    cards[index].2,
                    Style::default().fg(Color::DarkGray),
                )),
            ])
            .block(
                Block::default()
                    .title(format!(" {} ", cards[index].0))
                    .borders(Borders::ALL),
            )
            .style(
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )
            .alignment(Alignment::Center);
            frame.render_widget(card, *area);
        }

        let summary = Paragraph::new(vec![
            Line::from("State is loaded from data/admin_store and persisted on CRUD actions."),
            Line::from("Connections and scripts start empty and only reflect saved local records."),
            Line::from("Scripts execute local files from operations/ and write logs to data/admin_store/runs/."),
        ])
        .block(Block::default().title(" Summary ").borders(Borders::ALL))
        .wrap(Wrap { trim: true });
        frame.render_widget(summary, rows[1]);

        let shortcuts = Paragraph::new(vec![
            Line::from("Navigation: Tab or Left/Right to switch screens, Up/Down to move selection"),
            Line::from("CRUD: a create, e edit, d delete on Connections and Scripts"),
            Line::from("Scripts: Enter runs the selected local operation"),
            Line::from("Listener: t toggle state, p or Enter to type a new port"),
            Line::from("Modal editor: Enter or Ctrl+S save, Tab moves fields, Esc cancels"),
            Line::from("Global: q or Esc quits when no modal is open"),
        ])
        .block(Block::default().title(" Shortcuts ").borders(Borders::ALL))
        .wrap(Wrap { trim: true });
        frame.render_widget(shortcuts, rows[2]);
    }

    fn render_connections(&self, frame: &mut Frame<'_>, area: Rect) {
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
            .split(area);

        let header = Row::new(vec!["ID", "Host", "User", "Address", "Poll"])
            .style(Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD));
        let rows = self.data.connections.iter().map(|connection| {
            Row::new(vec![
                Cell::from(connection.id.to_string()),
                Cell::from(connection.hostname.clone()),
                Cell::from(connection.user.clone()),
                Cell::from(connection.address.clone()),
                Cell::from(connection.poll_interval.clone()),
            ])
        });

        let table = Table::new(
            rows,
            [
                Constraint::Length(6),
                Constraint::Length(14),
                Constraint::Length(12),
                Constraint::Length(16),
                Constraint::Length(10),
            ],
        )
        .header(header)
        .block(Block::default().title(" Active Connections ").borders(Borders::ALL))
        .highlight_style(Style::default().bg(Color::DarkGray))
        .highlight_symbol(">> ");

        let mut table_state = ratatui::widgets::TableState::default();
        if !self.data.connections.is_empty() {
            table_state.select(Some(self.connection_index));
        }
        frame.render_stateful_widget(table, columns[0], &mut table_state);

        let detail_text = if let Some(connection) = self.data.connections.get(self.connection_index) {
            vec![
                field_line("ID", connection.id.to_string()),
                field_line("Host", connection.hostname.as_str()),
                field_line("User", connection.user.as_str()),
                field_line("Address", connection.address.as_str()),
                field_line("Poll", connection.poll_interval.as_str()),
                Line::from(""),
                Line::from(connection.notes.as_str()),
                Line::from(""),
                Line::from("a add  e edit  d delete"),
            ]
        } else {
            vec![
                Line::from("No connections available."),
                Line::from(""),
                Line::from("Press a to create one."),
            ]
        };

        let details = Paragraph::new(detail_text)
            .block(Block::default().title(" Details ").borders(Borders::ALL))
            .wrap(Wrap { trim: true });
        frame.render_widget(details, columns[1]);
    }

    fn render_scripts(&self, frame: &mut Frame<'_>, area: Rect) {
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(area);

        let items = self
            .data
            .scripts
            .iter()
            .map(|script| {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("{:<16}", script.name),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(format!(" {}", script.language)),
                ]))
            })
            .collect::<Vec<_>>();
        let list = List::new(items)
            .block(Block::default().title(" Scripts ").borders(Borders::ALL))
            .highlight_style(Style::default().bg(Color::DarkGray))
            .highlight_symbol(">> ");

        let mut list_state = ListState::default();
        if !self.data.scripts.is_empty() {
            list_state.select(Some(self.script_index));
        }
        frame.render_stateful_widget(list, columns[0], &mut list_state);

        let body = if let Some(script) = self.data.scripts.get(self.script_index) {
            vec![
                field_line("Name", script.name.as_str()),
                field_line("Language", script.language.as_str()),
                field_line("Path", script.relative_path.as_str()),
                field_line("Last Run", script.last_run.as_str()),
                field_line("Status", script.last_status.as_str()),
                Line::from(""),
                Line::from(script.description.as_str()),
                Line::from(""),
                field_line(
                    "Output Log",
                    if script.last_output.is_empty() {
                        "not available".to_string()
                    } else {
                        script.last_output.clone()
                    },
                ),
                Line::from(""),
                Line::from("Enter run  a add  e edit  d delete"),
            ]
        } else {
            vec![
                Line::from("No scripts available."),
                Line::from(""),
                Line::from("Press a to create one. Files must live under operations/."),
            ]
        };

        let details = Paragraph::new(body)
            .block(Block::default().title(" Script Details ").borders(Borders::ALL))
            .wrap(Wrap { trim: true });
        frame.render_widget(details, columns[1]);
    }

    fn render_listener(&self, frame: &mut Frame<'_>, area: Rect) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(8),
                Constraint::Length(8),
                Constraint::Min(6),
            ])
            .split(area);

        let status = Paragraph::new(vec![
            field_line("State", self.data.listener_state.label()),
            field_line("Port", self.data.listener_port.to_string()),
            Line::from(""),
            Line::from("t toggles state"),
            Line::from("p or Enter opens typed port editor"),
        ])
        .block(Block::default().title(" Listener Control ").borders(Borders::ALL))
        .wrap(Wrap { trim: true });
        frame.render_widget(status, rows[0]);

        let checklist = Paragraph::new(vec![
            Line::from("[x] Terminal event loop online"),
            Line::from("[x] Disk-backed store"),
            Line::from("[x] TUI CRUD flows"),
            Line::from("[x] Typed listener port input"),
            Line::from("[x] No seeded connection or script records"),
        ])
        .block(Block::default().title(" Build Checklist ").borders(Borders::ALL))
        .wrap(Wrap { trim: true });
        frame.render_widget(checklist, rows[1]);

        let note = centered_paragraph(
            "Listener settings persist to data/admin_store/listener.cfg.\nPort input only accepts valid u16 values on save.",
            " Notes ",
        );
        frame.render_widget(Clear, rows[2]);
        frame.render_widget(note, rows[2]);
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: Rect) {
        let footer = Paragraph::new(self.status_message.as_str())
            .block(Block::default().title(" Status ").borders(Borders::ALL))
            .wrap(Wrap { trim: true });
        frame.render_widget(footer, area);
    }

    fn render_modal(&self, frame: &mut Frame<'_>, modal: &Modal) {
        let area = centered_rect(70, 60, frame.area());
        frame.render_widget(Clear, area);
        let block = Block::default()
            .title(format!(" {} ", modal.form().title))
            .borders(Borders::ALL)
            .style(Style::default().bg(Color::Black));
        frame.render_widget(block, area);

        let inner = area.inner(Margin {
            vertical: 1,
            horizontal: 2,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(4),
                Constraint::Length(3),
            ])
            .split(inner);

        let lines = modal
            .form()
            .fields
            .iter()
            .enumerate()
            .flat_map(|(index, field)| {
                let style = if index == modal.form().active_index {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Color::White)
                };
                [
                    Line::from(vec![
                        Span::styled(format!("{:<12}", field.label), style),
                        Span::raw(": "),
                        Span::styled(field.value.as_str(), style),
                    ]),
                    Line::from(""),
                ]
            })
            .collect::<Vec<_>>();

        let editor = Paragraph::new(lines)
            .block(Block::default().borders(Borders::NONE))
            .wrap(Wrap { trim: true });
        frame.render_widget(editor, chunks[0]);

        let help = Paragraph::new(vec![
            Line::from("Tab moves between fields. Enter or Ctrl+S saves. Esc cancels."),
            Line::from("Backspace deletes the last character in the active field."),
        ])
        .alignment(Alignment::Left)
        .wrap(Wrap { trim: true });
        frame.render_widget(help, chunks[1]);
    }
}

fn move_index(current: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }

    let current = current as isize;
    let len = len as isize;
    (current + delta).rem_euclid(len) as usize
}

fn clamp_index(current: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        current.min(len - 1)
    }
}

fn centered_paragraph<'a>(text: &'a str, title: &'a str) -> Paragraph<'a> {
    Paragraph::new(text)
        .block(Block::default().title(title).borders(Borders::ALL))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true })
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

fn field_line<T: Into<String>>(label: &str, value: T) -> Line<'static> {
    let value = value.into();
    Line::from(vec![
        Span::styled(format!("{label}: "), Style::default().fg(Color::Cyan)),
        Span::raw(value),
    ])
}

fn sanitize_field(input: &str) -> String {
    input.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

fn split_row<'a>(line: &'a str, expected: usize) -> io::Result<Vec<&'a str>> {
    let columns = line.split('\t').collect::<Vec<_>>();
    if columns.len() != expected {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected {expected} columns, found {}", columns.len()),
        ));
    }
    Ok(columns)
}

fn parse_u32(value: &str, label: &str) -> io::Result<u32> {
    value.trim().parse::<u32>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid {label}: {error}"),
        )
    })
}

fn parse_u16(value: &str, label: &str) -> io::Result<u16> {
    value.trim().parse::<u16>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid {label}: {error}"),
        )
    })
}

fn require_value(value: &str, label: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} is required"));
    }
    Ok(trimmed.to_string())
}

fn connection_form(connection: Option<&Connection>, suggested_id: u32) -> InputState {
    InputState::new(
        match connection {
            Some(_) => "Edit Connection",
            None => "Create Connection",
        },
        vec![
            (
                "id",
                connection
                    .map(|item| item.id.to_string())
                    .unwrap_or_else(|| suggested_id.to_string()),
            ),
            (
                "hostname",
                connection
                    .map(|item| item.hostname.clone())
                    .unwrap_or_default(),
            ),
            (
                "user",
                connection.map(|item| item.user.clone()).unwrap_or_default(),
            ),
            (
                "address",
                connection
                    .map(|item| item.address.clone())
                    .unwrap_or_default(),
            ),
            (
                "poll",
                connection
                    .map(|item| item.poll_interval.clone())
                    .unwrap_or_else(|| "00:01:00".to_string()),
            ),
            (
                "notes",
                connection
                    .map(|item| item.notes.clone())
                    .unwrap_or_default(),
            ),
        ],
    )
}

fn script_form(script: Option<&Script>) -> InputState {
    InputState::new(
        match script {
            Some(_) => "Edit Script",
            None => "Create Script",
        },
        vec![
            (
                "name",
                script.map(|item| item.name.clone()).unwrap_or_default(),
            ),
            (
                "language",
                script
                    .map(|item| item.language.clone())
                    .unwrap_or_else(|| "Shell".to_string()),
            ),
            (
                "path",
                script
                    .map(|item| item.relative_path.clone())
                    .unwrap_or_default(),
            ),
            (
                "description",
                script
                    .map(|item| item.description.clone())
                    .unwrap_or_default(),
            ),
        ],
    )
}

fn parse_connection_form(form: &InputState) -> Result<Connection, String> {
    if form.fields.len() != 6 {
        return Err("invalid connection form".to_string());
    }
    let id = parse_u32(form.fields[0].value.trim(), "connection id").map_err(|e| e.to_string())?;
    Ok(Connection {
        id,
        hostname: require_value(&form.fields[1].value, "hostname")?,
        user: require_value(&form.fields[2].value, "user")?,
        address: require_value(&form.fields[3].value, "address")?,
        poll_interval: require_value(&form.fields[4].value, "poll interval")?,
        notes: require_value(&form.fields[5].value, "notes")?,
    })
}

fn parse_script_form(form: &InputState) -> Result<Script, String> {
    if form.fields.len() != 4 {
        return Err("invalid script form".to_string());
    }
    Ok(Script {
        name: require_value(&form.fields[0].value, "name")?,
        language: require_value(&form.fields[1].value, "language")?,
        relative_path: require_value(&form.fields[2].value, "path")?,
        last_run: "never".to_string(),
        last_status: "never run".to_string(),
        last_output: String::new(),
        description: require_value(&form.fields[3].value, "description")?,
    })
}

fn run_local_operation(path: &Path) -> io::Result<Output> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let workdir = path.parent().unwrap_or_else(|| Path::new("."));

    match extension.as_str() {
        "ps1" => Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(path)
            .current_dir(workdir)
            .output(),
        "bat" | "cmd" => Command::new("cmd")
            .arg("/C")
            .arg(path)
            .current_dir(workdir)
            .output(),
        "exe" | "com" => Command::new(path).current_dir(workdir).output(),
        "py" => Command::new("python")
            .arg(path)
            .current_dir(workdir)
            .output(),
        "sh" => Command::new("sh").arg(path).current_dir(workdir).output(),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported script type; use .ps1, .bat, .cmd, .exe, .com, .py, or .sh",
        )),
    }
}

fn format_execution_log(path: &Path, timestamp: &str, status: &str, output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    format!(
        "timestamp={timestamp}\npath={}\nstatus={status}\nexit_code={:?}\n\n[stdout]\n{}\n\n[stderr]\n{}\n",
        path.display(),
        output.status.code(),
        stdout,
        stderr
    )
}

fn slugify(input: &str) -> String {
    let slug = input
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect::<String>();
    slug.trim_matches('-').to_ascii_lowercase()
}

fn current_timestamp_label() -> String {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs().to_string(),
        Err(_) => "0".to_string(),
    }
}
