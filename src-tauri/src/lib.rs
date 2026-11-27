use std::{
    collections::HashMap,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tauri::{AppHandle, Emitter, Manager, State};

mod account;
mod activity_log;
mod agent_files;
mod chat_stream;
mod configuration_transfer;
mod git_panel;
pub mod preferences;
mod providers;
mod sync;
mod terminal_flow;
mod terminal_output;
mod terminal_prediction;

use terminal_flow::TerminalOutputFlow;
use terminal_output::TerminalOutput;

struct TerminalIo {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
}

struct TerminalSession {
    io: Arc<Mutex<TerminalIo>>,
    child: Box<dyn Child + Send + Sync>,
    shell: String,
    output_flow: Arc<TerminalOutputFlow>,
}

#[derive(Default)]
struct PtyStore {
    state: Mutex<PtyState>,
}

#[derive(Default)]
struct PtyState {
    sessions: HashMap<String, TerminalSession>,
    shutting_down: bool,
}

const MAX_TERMINAL_ID_BYTES: usize = 100;
const MAX_TERMINAL_INPUT_BYTES: usize = 1_000_000;
const MAX_TERMINAL_SESSIONS: usize = 16;

fn valid_terminal_id(terminal_id: &str) -> bool {
    !terminal_id.trim().is_empty()
        && terminal_id.len() <= MAX_TERMINAL_ID_BYTES
        && terminal_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_terminal_input(data: &str) -> Result<(), String> {
    if data.len() > MAX_TERMINAL_INPUT_BYTES {
        Err("La entrada supera el límite de 1 MB por envío.".into())
    } else {
        Ok(())
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.output_flow.close();
        if !matches!(self.child.try_wait(), Ok(Some(_))) && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
    }
}

impl PtyStore {
    fn shutdown(&self) {
        let sessions = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.shutting_down = true;
            std::mem::take(&mut state.sessions)
        };
        drop(sessions);
    }
}

fn git_bash_path() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("ProgramFiles").map(|root| PathBuf::from(root).join("Git/bin/bash.exe")),
        std::env::var_os("LOCALAPPDATA")
            .map(|root| PathBuf::from(root).join("Programs/Git/bin/bash.exe")),
        Some(PathBuf::from(r"C:\Program Files\Git\bin\bash.exe")),
    ];

    candidates.into_iter().flatten().find(|path| path.is_file())
}

const BASH_PROMPT_COMMAND: &str = r#"__laural_status=$?; __laural_last_status=$__laural_status; printf '\033]133;D;%s\007' "$__laural_status""#;

fn shell_command(
    shell: &str,
    power_shell_prediction_enabled: bool,
) -> Result<CommandBuilder, String> {
    match shell {
        "powershell" => {
            let mut command = CommandBuilder::new("powershell.exe");
            command.arg("-NoLogo");
            command.arg("-NoExit");
            command.arg("-Command");
            let startup = r#"
                $global:__lauralLastHistoryId = $null
                $global:__lauralOriginalPrompt = $function:prompt
                function global:prompt {
                    $success = $?
                    $last = Get-History -Count 1
                    $code = if ($success) { 0 } elseif ($global:LASTEXITCODE) { $global:LASTEXITCODE } else { 1 }
                    $global:__lauralLastExitCode = $code
                    $out = ''
                    if ($null -ne $global:__lauralLastHistoryId) {
                        if ($last -and $last.Id -ne $global:__lauralLastHistoryId) { $out += "$([char]27)]133;D;$code`a" }
                        else { $out += "$([char]27)]133;D`a" }
                    }
                    $out += "$([char]27)]133;A`a"
                    if ($global:__lauralOriginalPrompt) { $out += (& $global:__lauralOriginalPrompt) }
                    else { $out += "PS $($executionContext.SessionState.Path.CurrentLocation)> " }
                    $out += "$([char]27)]133;B`a"
                    $global:__lauralLastHistoryId = if ($last) { $last.Id } else { 0 }
                    return $out
                }
            "#;
            command.arg(terminal_prediction::startup_command(
                shell,
                power_shell_prediction_enabled,
                startup,
            ));
            Ok(command)
        }
        "cmd" => {
            let mut command = CommandBuilder::new("cmd.exe");
            command.arg("/d");
            let existing_prompt = std::env::var("PROMPT").unwrap_or_else(|_| "$P$G".to_string());
            command.env(
                "PROMPT",
                format!("$E]133;D$E\\$E]133;A$E\\{existing_prompt}$E]133;B$E\\"),
            );
            Ok(command)
        }
        "wsl" => {
            let mut command = CommandBuilder::new("wsl.exe");
            command.env("PROMPT_COMMAND", BASH_PROMPT_COMMAND);
            let existing = std::env::var("WSLENV").unwrap_or_default();
            let wsl_env = if existing
                .split(':')
                .any(|item| item.split('/').next() == Some("PROMPT_COMMAND"))
            {
                existing
            } else if existing.is_empty() {
                "PROMPT_COMMAND".to_string()
            } else {
                format!("{existing}:PROMPT_COMMAND")
            };
            command.env("WSLENV", wsl_env);
            Ok(command)
        }
        "git-bash" => {
            let path = git_bash_path().ok_or_else(|| {
                "No encuentro Git Bash. Instala Git for Windows o revisa su ubicación.".to_string()
            })?;
            let mut command = CommandBuilder::new(path);
            command.args(["--login", "-i"]);
            command.env("PROMPT_COMMAND", BASH_PROMPT_COMMAND);
            Ok(command)
        }
        _ => Err("Shell no admitido.".to_string()),
    }
}

#[tauri::command]
fn create_terminal(
    app: AppHandle,
    state: State<'_, PtyStore>,
    terminal_id: String,
    shell: String,
    cwd: Option<String>,
    rows: u16,
    cols: u16,
    power_shell_prediction_enabled: bool,
) -> Result<(), String> {
    if !valid_terminal_id(&terminal_id) {
        return Err("El identificador de la terminal no es válido.".to_string());
    }

    let mut state = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?;
    if state.shutting_down {
        return Err("Laural se está cerrando.".into());
    }
    if state.sessions.contains_key(&terminal_id) {
        return Ok(());
    }
    if state.sessions.len() >= MAX_TERMINAL_SESSIONS {
        return Err("Has alcanzado el límite de 16 terminales abiertas.".into());
    }

    let mut command = shell_command(&shell, power_shell_prediction_enabled)?;
    if let Some(cwd) = cwd {
        let path = Path::new(&cwd);
        if !path.is_dir() {
            return Err("La carpeta de inicio no existe.".to_string());
        }
        command.cwd(path);
    } else if let Some(home) = std::env::var_os("USERPROFILE") {
        command.cwd(home);
    }

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: rows.clamp(8, 200),
            cols: cols.clamp(20, 400),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("No se pudo crear la terminal: {error}"))?;

    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| format!("No se pudo leer la terminal: {error}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| format!("No se pudo escribir en la terminal: {error}"))?;

    let child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| format!("No se pudo iniciar el shell: {error}"))?;
    let session = TerminalSession {
        io: Arc::new(Mutex::new(TerminalIo {
            master: pair.master,
            writer,
        })),
        child,
        shell: shell.clone(),
        output_flow: Arc::new(TerminalOutputFlow::default()),
    };
    let reader_id = terminal_id.clone();
    let session_id = terminal_id.clone();
    let output_flow = Arc::clone(&session.output_flow);
    let (start_reader, wait_for_registration) = mpsc::channel();
    thread::Builder::new()
        .name(format!("laural-pty-{terminal_id}"))
        .spawn(move || {
            if wait_for_registration.recv().is_err() {
                return;
            }
            let output_event = format!("terminal-output-{reader_id}");
            let exit_event = format!("terminal-exit-{reader_id}");
            let mut buffer = [0_u8; 32 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(length) => {
                        if !output_flow.reserve(length) {
                            break;
                        }
                        if app
                            .emit(&output_event, TerminalOutput::from_bytes(&buffer[..length]))
                            .is_err()
                        {
                            let _ = output_flow.acknowledge(length);
                            break;
                        }
                    }
                }
            }
            let _ = app.emit(&exit_event, ());
        })
        .map_err(|error| format!("No se pudo iniciar la lectura de la terminal: {error}"))?;

    state.sessions.insert(terminal_id, session);
    if start_reader.send(()).is_err() {
        if let Some(session) = state.sessions.remove(&session_id) {
            drop(session);
        }
        return Err("No se pudo iniciar la lectura de la terminal.".into());
    }
    Ok(())
}

#[tauri::command]
fn ack_terminal_output(
    state: State<'_, PtyStore>,
    terminal_id: String,
    bytes: usize,
) -> Result<(), String> {
    let flow = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?
        .sessions
        .get(&terminal_id)
        .map(|session| Arc::clone(&session.output_flow))
        .ok_or_else(|| "La terminal ya no está disponible.".to_string())?;
    if flow.acknowledge(bytes) {
        Ok(())
    } else {
        Err("La confirmación de salida no es válida.".to_string())
    }
}

#[tauri::command]
fn write_terminal(
    state: State<'_, PtyStore>,
    terminal_id: String,
    data: String,
) -> Result<(), String> {
    validate_terminal_input(&data)?;
    let session = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?
        .sessions
        .get(&terminal_id)
        .map(|session| Arc::clone(&session.io))
        .ok_or_else(|| "La terminal ya no está disponible.".to_string())?;
    let mut session = session
        .lock()
        .map_err(|_| "No se pudo escribir en la terminal.".to_string())?;
    session
        .writer
        .write_all(data.as_bytes())
        .and_then(|_| session.writer.flush())
        .map_err(|error| format!("No se pudo escribir en la terminal: {error}"))
}

#[tauri::command]
fn resize_terminal(
    state: State<'_, PtyStore>,
    terminal_id: String,
    rows: u16,
    cols: u16,
) -> Result<(), String> {
    let session = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?
        .sessions
        .get(&terminal_id)
        .map(|session| Arc::clone(&session.io))
        .ok_or_else(|| "La terminal ya no está disponible.".to_string())?;
    let session = session
        .lock()
        .map_err(|_| "No se pudo redimensionar la terminal.".to_string())?;
    session
        .master
        .resize(PtySize {
            rows: rows.clamp(8, 200),
            cols: cols.clamp(20, 400),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("No se pudo redimensionar la terminal: {error}"))
}

#[tauri::command]
fn close_terminal(state: State<'_, PtyStore>, terminal_id: String) -> Result<(), String> {
    let mut state = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?;
    let session = state.sessions.remove(&terminal_id);
    drop(state);
    drop(session);
    Ok(())
}

fn valid_agent_completion_token(token: &str) -> bool {
    token.len() == 36
        && token.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn agent_command_input(
    shell: &str,
    command: &str,
    completion_token: Option<&str>,
) -> Result<String, &'static str> {
    let token = completion_token
        .filter(|token| valid_agent_completion_token(token))
        .ok_or("No se pudo crear una marca segura para completar el comando.")?;
    let mut input = command.trim().to_string();
    input.push('\r');
    let marker = match shell {
        "cmd" => format!("echo \u{1b}]777;{token};%ERRORLEVEL%\u{7}\r"),
        "powershell" => format!(
            "[Console]::Write(([char]27).ToString() + ']777;{token};' + [string]$global:__lauralLastExitCode + [char]7)\r"
        ),
        "wsl" | "git-bash" => {
            format!("printf '\\033]777;{token};%s\\007' \"$__laural_last_status\"\r")
        }
        _ => return Err("El shell no está admitido para completar el comando del agente."),
    };
    input.push_str(&marker);
    Ok(input)
}

#[tauri::command]
fn run_agent_command(
    app: AppHandle,
    state: State<'_, PtyStore>,
    terminal_id: String,
    command: String,
    approved: bool,
    completion_token: Option<String>,
) -> Result<(), String> {
    let sessions = state
        .state
        .lock()
        .map_err(|_| "No se pudo acceder al registro de terminales.".to_string())?;
    let terminal = sessions
        .sessions
        .get(&terminal_id)
        .ok_or_else(|| "La terminal seleccionada ya no está disponible.".to_string())?;
    let command =
        match providers::authorize_agent_command(&app, &terminal.shell, &command, approved) {
            Ok(command) => command,
            Err(error) => {
                activity_log::record(
                    &app,
                    activity_log::ActivityAction::Command,
                    activity_log::ActivityOutcome::Rejected,
                );
                return Err(error);
            }
        };
    let session = Arc::clone(&terminal.io);
    let shell = terminal.shell.clone();
    drop(sessions);
    let input = agent_command_input(&shell, &command, completion_token.as_deref())?;
    let mut session = session
        .lock()
        .map_err(|_| "No se pudo escribir en la terminal.".to_string())?;
    let result = session
        .writer
        .write_all(input.as_bytes())
        .and_then(|_| session.writer.flush())
        .map_err(|error| format!("No se pudo enviar el comando: {error}"));
    activity_log::record(
        &app,
        activity_log::ActivityAction::Command,
        if result.is_ok() {
            activity_log::ActivityOutcome::Submitted
        } else {
            activity_log::ActivityOutcome::Failed
        },
    );
    result
}

#[tauri::command]
fn apply_agent_file(
    app: AppHandle,
    project_path: String,
    relative_path: String,
    content: String,
    approved: bool,
) -> Result<String, String> {
    let keep_backups = providers::get_agent_settings(app.clone())?.backup_retention;
    let result = agent_files::save_with_retention(
        Path::new(&project_path),
        &relative_path,
        content.as_bytes(),
        approved,
        keep_backups,
    );
    activity_log::record(
        &app,
        activity_log::ActivityAction::FileWrite,
        if result.is_ok() {
            activity_log::ActivityOutcome::Completed
        } else if !approved {
            activity_log::ActivityOutcome::Rejected
        } else {
            activity_log::ActivityOutcome::Failed
        },
    );
    result
}

#[tauri::command]
fn list_agent_backups(project_path: String, relative_path: String) -> Result<Vec<String>, String> {
    agent_files::list_backups(Path::new(&project_path), &relative_path)
}

#[tauri::command]
fn restore_agent_backup(
    app: AppHandle,
    project_path: String,
    relative_path: String,
    version: String,
    approved: bool,
) -> Result<String, String> {
    let keep_backups = providers::get_agent_settings(app.clone())?.backup_retention;
    let result = agent_files::restore_with_retention(
        Path::new(&project_path),
        &relative_path,
        &version,
        approved,
        keep_backups,
    );
    activity_log::record(
        &app,
        activity_log::ActivityAction::FileRestore,
        if result.is_ok() {
            activity_log::ActivityOutcome::Completed
        } else if !approved {
            activity_log::ActivityOutcome::Rejected
        } else {
            activity_log::ActivityOutcome::Failed
        },
    );
    result
}
#[tauri::command]
fn clear_agent_backups(
    app: AppHandle,
    project_path: String,
    relative_path: String,
    approved: bool,
) -> Result<usize, String> {
    let result = agent_files::clear_backups(Path::new(&project_path), &relative_path, approved);
    activity_log::record(
        &app,
        activity_log::ActivityAction::BackupCleanup,
        if result.is_ok() {
            activity_log::ActivityOutcome::Completed
        } else if !approved {
            activity_log::ActivityOutcome::Rejected
        } else {
            activity_log::ActivityOutcome::Failed
        },
    );
    result
}
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(PtyStore::default())
        .manage(providers::ChatStreamRegistry::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            account::account_session_status,
            account::start_account_login,
            account::clear_account_session,
            account::delete_account,
            account::clear_deleted_account_local_data,
            account::list_account_sessions,
            account::revoke_account_session,
            account::revoke_other_account_sessions,
            account::get_account_mfa_status,
            account::get_account_passkeys_enabled,
            account::start_passkey_management,
            account::start_totp_enrollment,
            account::confirm_totp_enrollment,
            account::complete_totp_enrollment,
            account::cancel_totp_enrollment,
            account::rotate_account_recovery_codes,
            account::disable_account_totp,
            sync::read_remote_preferences,
            sync::read_remote_preference_history,
            sync::delete_remote_preference_history,
            sync::restore_remote_preference_history,
            sync::write_remote_preferences,
            sync::confirm_remote_preferences,
            sync::sync_local_preferences,
            sync::get_preference_sync_status,
            create_terminal,
            write_terminal,
            resize_terminal,
            close_terminal,
            ack_terminal_output,
            activity_log::get_agent_activity,
            activity_log::clear_agent_activity,
            run_agent_command,
            apply_agent_file,
            list_agent_backups,
            restore_agent_backup,
            clear_agent_backups,
            git_panel::get_git_status,
            git_panel::get_git_diff,
            providers::get_provider,
            providers::get_providers,
            providers::export_configuration,
            providers::get_preference_snapshot,
            providers::apply_remote_preference_snapshot,
            providers::import_configuration,
            providers::preview_configuration,
            providers::select_provider,
            providers::test_provider,
            providers::save_provider,
            providers::send_chat,
            providers::send_chat_stream,
            providers::cancel_chat_stream,
            providers::cancel_agent_plan,
            providers::preview_context,
            providers::get_agent_settings,
            providers::save_agent_settings,
            providers::plan_agent
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<PtyStore>().shutdown();
            }
        });
}

#[cfg(test)]
mod terminal_policy_tests {
    use super::*;

    #[test]
    fn terminal_ids_only_allow_safe_event_name_characters() {
        assert!(valid_terminal_id("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!valid_terminal_id("terminal/output"));
        assert!(!valid_terminal_id("terminal\noutput"));
        assert!(!valid_terminal_id("sesión"));
        assert!(!valid_terminal_id(&"x".repeat(MAX_TERMINAL_ID_BYTES + 1)));
    }

    #[test]
    fn keeps_a_fixed_limit_on_open_terminal_sessions() {
        assert!(MAX_TERMINAL_SESSIONS > 0);
        assert_eq!(MAX_TERMINAL_SESSIONS, 16);
    }

    #[test]
    fn cmd_agent_command_reports_the_real_exit_code_with_a_nonce() {
        let token = "550e8400-e29b-41d4-a716-446655440000";
        let input = agent_command_input("cmd", "ver", Some(token)).unwrap();
        assert_eq!(
            input,
            format!("ver\recho \u{1b}]777;{token};%ERRORLEVEL%\u{7}\r")
        );
    }

    #[test]
    fn agent_shells_emit_their_own_exit_code_marker() {
        let token = "550e8400-e29b-41d4-a716-446655440000";
        assert!(
            agent_command_input("powershell", "Get-Location", Some(token))
                .unwrap()
                .contains("$global:__lauralLastExitCode")
        );
        assert!(
            agent_command_input("wsl", "pwd", Some(token))
                .unwrap()
                .contains("$__laural_last_status")
        );
        assert!(
            agent_command_input("git-bash", "pwd", Some(token))
                .unwrap()
                .contains("$__laural_last_status")
        );
    }

    #[test]
    fn cmd_completion_token_must_be_a_uuid_before_entering_the_shell() {
        for token in [
            "",
            "550e8400-e29b-41d4-a716-44665544000!",
            "550e8400e29b41d4a716446655440000",
        ] {
            assert!(!valid_agent_completion_token(token));
            assert!(agent_command_input("cmd", "ver", Some(token)).is_err());
        }
        assert!(valid_agent_completion_token(
            "550e8400-e29b-41d4-a716-446655440000"
        ));
        assert!(agent_command_input("cmd", "ver", None).is_err());
        assert!(
            agent_command_input(
                "unknown",
                "pwd",
                Some("550e8400-e29b-41d4-a716-446655440000")
            )
            .is_err()
        );
    }
}

#[cfg(all(test, windows))]
mod terminal_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    struct TestChild(Box<dyn Child + Send + Sync>);

    impl Drop for TestChild {
        fn drop(&mut self) {
            if !matches!(self.0.try_wait(), Ok(Some(_))) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }

    #[test]
    fn limita_identificadores_y_entradas_de_terminal() {
        assert!(valid_terminal_id("sesion-1"));
        assert!(!valid_terminal_id(&"x".repeat(MAX_TERMINAL_ID_BYTES + 1)));
        assert!(!valid_terminal_id("sesion\n1"));
        assert!(validate_terminal_input(&"x".repeat(MAX_TERMINAL_INPUT_BYTES)).is_ok());
        assert!(validate_terminal_input(&"x".repeat(MAX_TERMINAL_INPUT_BYTES + 1)).is_err());
    }

    #[test]
    fn el_cierre_de_la_aplicacion_termina_el_shell_con_la_entrada_ocupada() {
        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let writer = pair.master.take_writer().unwrap();
        let child = pair
            .slave
            .spawn_command(CommandBuilder::new("cmd.exe"))
            .unwrap();
        drop(pair.slave);
        let io = Arc::new(Mutex::new(TerminalIo {
            master: pair.master,
            writer,
        }));
        let store = PtyStore::default();
        store.state.lock().unwrap().sessions.insert(
            "sesion".into(),
            TerminalSession {
                io: Arc::clone(&io),
                child,
                shell: "cmd".into(),
                output_flow: Arc::new(TerminalOutputFlow::default()),
            },
        );
        let (done, result) = mpsc::channel();
        let busy = io.lock().unwrap();
        let shutdown = thread::spawn(move || {
            store.shutdown();
            store.shutdown();
            let state = store.state.lock().unwrap();
            done.send(state.shutting_down && state.sessions.is_empty())
                .unwrap();
        });
        let closed = result.recv_timeout(Duration::from_secs(10));
        drop(busy);
        drop(io);
        assert!(closed.expect("el cierre quedó bloqueado por la entrada"));
        shutdown.join().unwrap();
        let (eof, result) = mpsc::channel();
        thread::spawn(move || {
            let mut bytes = [0; 4096];
            while matches!(reader.read(&mut bytes), Ok(n) if n > 0) {}
            let _ = eof.send(());
        });
        result
            .recv_timeout(Duration::from_secs(10))
            .expect("el lector sigue abierto");
    }

    #[test]
    fn ctrl_c_interrumpe_ping_en_cmd_y_devuelve_el_prompt() {
        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut reader = pair.master.try_clone_reader().unwrap();
        let mut writer = pair.master.take_writer().unwrap();
        let child = pair
            .slave
            .spawn_command(shell_command("cmd", false).unwrap())
            .unwrap();
        drop(pair.slave);
        let (sent, received) = mpsc::channel();
        thread::spawn(move || {
            let mut chunk = [0; 4096];
            while let Ok(count) = reader.read(&mut chunk) {
                if count == 0 || sent.send(chunk[..count].to_vec()).is_err() {
                    break;
                }
            }
        });

        let mut output = Vec::new();
        let mut answered_cursor = false;
        let startup_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < startup_deadline && !output.windows(5).any(|part| part == b"133;A") {
            if let Ok(bytes) = received.recv_timeout(Duration::from_millis(100)) {
                output.extend(bytes);
                if !answered_cursor && output.windows(4).any(|part| part == b"\x1b[6n") {
                    writer.write_all(b"\x1b[1;1R").unwrap();
                    writer.flush().unwrap();
                    answered_cursor = true;
                }
            }
        }
        let shell_ready = output.windows(5).any(|part| part == b"133;A");

        let mut ping_started = false;
        if shell_ready {
            writer.write_all(b"ping -t 127.0.0.1\r").unwrap();
            writer.flush().unwrap();
            let ping_deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < ping_deadline && !ping_started {
                if let Ok(bytes) = received.recv_timeout(Duration::from_millis(100)) {
                    output.extend(bytes);
                    ping_started = output.windows(13).any(|part| part == b"Haciendo ping")
                        || output.windows(8).any(|part| part == b"Pinging ")
                        || ["Reply from 127.0.0.1", "Respuesta desde 127.0.0.1"]
                            .iter()
                            .any(|marker| {
                                output
                                    .windows(marker.len())
                                    .any(|part| part == marker.as_bytes())
                            });
                }
            }
        }

        let mut shell_returned = false;
        if ping_started {
            writer
                .write_all(b"\x03echo LAURAL_AFTER_INTERRUPT\r")
                .unwrap();
            writer.flush().unwrap();
            let return_deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < return_deadline && !shell_returned {
                if let Ok(bytes) = received.recv_timeout(Duration::from_millis(100)) {
                    output.extend(bytes);
                    shell_returned = output
                        .windows(b"LAURAL_AFTER_INTERRUPT".len())
                        .any(|part| part == b"LAURAL_AFTER_INTERRUPT");
                }
            }
        }

        drop(writer);
        drop(pair.master);
        let mut child = child;
        if child.try_wait().unwrap().is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
        assert!(
            answered_cursor,
            "ConPTY no solicitó/recibió posición del cursor"
        );
        assert!(shell_ready, "CMD no mostró el prompt dentro del plazo");
        assert!(ping_started, "CMD no inició ping dentro del plazo");
        assert!(shell_returned, "Ctrl+C no devolvió el prompt CMD");
    }

    #[test]
    #[ignore = "prueba manual de carga de salida PTY con ventanas de créditos"]
    fn carga_concurrente_de_salida_en_el_limite_de_terminales() {
        let session_count = 4;
        let line_count = 2_100;
        let started = Instant::now();
        let (output_tx, output_rx) = mpsc::channel::<(usize, Option<Vec<u8>>)>();
        let mut masters: Vec<Box<dyn MasterPty + Send>> = Vec::with_capacity(session_count);
        let mut writers: Vec<Box<dyn Write + Send>> = Vec::with_capacity(session_count);
        let mut children: Vec<TestChild> = Vec::with_capacity(session_count);
        let mut readers = Vec::with_capacity(session_count);
        let mut output_flows = Vec::with_capacity(session_count);

        for session in 0..session_count {
            let pair = native_pty_system().openpty(PtySize::default()).unwrap();
            let mut reader = pair.master.try_clone_reader().unwrap();
            let child = pair
                .slave
                .spawn_command(shell_command("cmd", false).unwrap())
                .unwrap();
            drop(pair.slave);
            writers.push(pair.master.take_writer().unwrap());

            let output_tx = output_tx.clone();
            let output_flow = Arc::new(TerminalOutputFlow::default());
            let reader_flow = Arc::clone(&output_flow);
            readers.push(thread::spawn(move || {
                let mut buffer = [0_u8; 32 * 1024];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) | Err(_) => {
                            let _ = output_tx.send((session, None));
                            break;
                        }
                        Ok(length) => {
                            if !reader_flow.reserve(length) {
                                break;
                            }
                            if output_tx
                                .send((session, Some(buffer[..length].to_vec())))
                                .is_err()
                            {
                                let _ = reader_flow.acknowledge(length);
                                break;
                            }
                        }
                    }
                }
            }));
            output_flows.push(output_flow);
            masters.push(pair.master);
            children.push(TestChild(child));
        }
        let sessions_spawned_at = Instant::now();
        drop(output_tx);

        let markers: Vec<_> = (0..session_count)
            .map(|session| {
                format!("LAURAL-LOAD-{session}-{line_count}-abcdefghijklmnopqrstuvwxyz")
                    .into_bytes()
            })
            .collect();
        let mut outputs = vec![Vec::new(); session_count];
        let mut cursor_answered = vec![false; session_count];
        let probes: Vec<_> = (0..session_count)
            .map(|session| format!("LAURAL-PROBE-{session}").into_bytes())
            .collect();
        let mut probe_sent = vec![false; session_count];
        let mut probe_ready = vec![false; session_count];
        let mut script_sent = vec![false; session_count];
        let mut marker_received = vec![false; session_count];
        let mut exit_sent = vec![false; session_count];
        let mut completed = vec![false; session_count];
        let mut first_script_sent_at = None;
        let mut last_script_sent_at = None;
        let mut output_completed_at = None;
        let mut total_bytes = 0;
        while completed.iter().any(|done| !done) {
            let (session, bytes) = output_rx
                .recv_timeout(Duration::from_secs(30))
                .unwrap_or_else(|_| {
                    panic!(
                        "PTY inactivo: cursores={}, sondas={}, respuestas={}, scripts={}, marcas={}, bytes={:?}",
                        cursor_answered.iter().filter(|value| **value).count(),
                        probe_sent.iter().filter(|value| **value).count(),
                        probe_ready.iter().filter(|value| **value).count(),
                        script_sent.iter().filter(|value| **value).count(),
                        marker_received.iter().filter(|value| **value).count(),
                        outputs.iter().map(Vec::len).collect::<Vec<_>>(),
                    )
                });
            let Some(bytes) = bytes else {
                panic!("La sesión PTY {session} terminó antes de producir su marca final");
            };
            total_bytes += bytes.len();
            outputs[session].extend_from_slice(&bytes);

            if !cursor_answered[session]
                && outputs[session]
                    .windows(4)
                    .any(|window| window == b"\x1b[6n")
            {
                writers[session].write_all(b"\x1b[1;1R").unwrap();
                writers[session].flush().unwrap();
                cursor_answered[session] = true;
            }
            if !probe_sent[session] && outputs[session].windows(5).any(|window| window == b"133;B")
            {
                thread::sleep(Duration::from_millis(50));
                let probe = format!("echo LAURAL-PROBE-{session}");
                writers[session].write_all(probe.as_bytes()).unwrap();
                writers[session].write_all(b"\r").unwrap();
                writers[session].flush().unwrap();
                probe_sent[session] = true;
            }
            let probe_occurrences = outputs[session]
                .windows(probes[session].len())
                .filter(|window| *window == probes[session])
                .count();
            let prompt_after_probe = outputs[session]
                .windows(probes[session].len())
                .rposition(|window| window == probes[session])
                .is_some_and(|position| {
                    let after_probe = position + probes[session].len();
                    outputs[session][after_probe..]
                        .windows(5)
                        .any(|window| window == b"133;B")
                });
            if !probe_ready[session] && probe_occurrences >= 2 && prompt_after_probe {
                thread::sleep(Duration::from_millis(50));
                let now = Instant::now();
                first_script_sent_at.get_or_insert(now);
                last_script_sent_at = Some(now);
                let script = format!(
                    "for /L %i in (1,1,{line_count}) do @echo LAURAL-LOAD-{session}-%i-abcdefghijklmnopqrstuvwxyz"
                );
                writers[session].write_all(script.as_bytes()).unwrap();
                writers[session].write_all(b"\r").unwrap();
                writers[session].flush().unwrap();
                probe_ready[session] = true;
                script_sent[session] = true;
            }
            if script_sent[session]
                && !marker_received[session]
                && outputs[session]
                    .windows(markers[session].len())
                    .any(|window| window == markers[session])
            {
                marker_received[session] = true;
                if marker_received.iter().all(|received| *received) {
                    output_completed_at = Some(Instant::now());
                }
                writers[session].write_all(b"exit 0\r").unwrap();
                writers[session].flush().unwrap();
                exit_sent[session] = true;
            }
            assert!(output_flows[session].acknowledge(bytes.len()));
            completed[session] = exit_sent[session];
        }

        for (session, child) in children.iter_mut().enumerate() {
            let deadline = Instant::now() + Duration::from_secs(5);
            let status = loop {
                if let Some(status) = child.0.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() >= deadline {
                    panic!("La sesión PTY {session} no terminó tras emitir la marca final");
                }
                thread::sleep(Duration::from_millis(20));
            };
            assert_eq!(status.exit_code(), 0, "La sesión PTY {session} falló");
        }
        let children_exited_at = Instant::now();

        drop(masters);
        let mut readers_finished = 0;
        while readers_finished < session_count {
            let (session, bytes) = output_rx
                .recv_timeout(Duration::from_secs(30))
                .expect("los lectores PTY no terminaron tras cerrar las sesiones");
            if let Some(bytes) = bytes {
                total_bytes += bytes.len();
                outputs[session].extend_from_slice(&bytes);
                assert!(output_flows[session].acknowledge(bytes.len()));
            } else {
                readers_finished += 1;
            }
        }
        for reader in readers {
            reader.join().unwrap();
        }
        for flow in output_flows {
            flow.close();
        }
        for (session, output) in outputs.iter().enumerate() {
            let line_prefix = format!("LAURAL-LOAD-{session}-").into_bytes();
            let received_lines = output
                .windows(line_prefix.len())
                .filter(|window| *window == line_prefix.as_slice())
                .count();
            assert!(
                received_lines >= line_count,
                "La sesión PTY {session} recibió {received_lines} líneas identificables"
            );
            assert!(
                output
                    .windows(markers[session].len())
                    .any(|window| window == markers[session]),
                "La sesión PTY {session} no recibió su última línea"
            );
            for (other, marker) in markers.iter().enumerate() {
                if other != session {
                    assert!(
                        !output.windows(marker.len()).any(|window| window == marker),
                        "La salida de la sesión {session} se mezcló con la sesión {other}"
                    );
                }
            }
        }

        let elapsed = started.elapsed();
        let first_script_sent_at = first_script_sent_at.expect("ningún shell llegó al prompt");
        let last_script_sent_at = last_script_sent_at.expect("no se inició ningún comando");
        let output_completed_at =
            output_completed_at.expect("no se recibió la marca de todas las sesiones");
        let spawn_seconds = sessions_spawned_at.duration_since(started).as_secs_f64();
        let prompt_seconds = first_script_sent_at
            .duration_since(sessions_spawned_at)
            .as_secs_f64();
        let dispatch_seconds = last_script_sent_at
            .duration_since(first_script_sent_at)
            .as_secs_f64();
        let output_seconds = output_completed_at
            .duration_since(first_script_sent_at)
            .as_secs_f64();
        let shutdown_seconds = children_exited_at
            .duration_since(output_completed_at)
            .as_secs_f64();
        println!(
            "{session_count} sesiones CMD; {} líneas; {total_bytes} bytes; creación {:.2} s; primer prompt {:.2} s; despacho {:.2} s; salida hasta última marca {:.2} s ({:.1} KiB/s); cierre {:.2} s; total {:.2} s",
            session_count * line_count,
            spawn_seconds,
            prompt_seconds,
            dispatch_seconds,
            output_seconds,
            total_bytes as f64 / output_seconds / 1024.0,
            shutdown_seconds,
            elapsed.as_secs_f64(),
        );
    }

    // WSL and Git Bash are optional installations on end-user machines and CI runners.
    #[test]
    #[ignore = "requiere PowerShell, CMD, Git Bash y una distribución WSL instalados"]
    fn ciclo_de_vida_de_los_cuatro_shells() {
        for shell in ["cmd", "powershell", "git-bash", "wsl"] {
            let pair = native_pty_system().openpty(PtySize::default()).unwrap();
            let mut reader = pair.master.try_clone_reader().unwrap();
            let mut writer = pair.master.take_writer().unwrap();
            let mut child = pair
                .slave
                .spawn_command(shell_command(shell, false).unwrap())
                .unwrap();
            drop(pair.slave);
            let (sent, received) = mpsc::channel();
            thread::spawn(move || {
                let mut chunk = [0; 4096];
                while let Ok(count) = reader.read(&mut chunk) {
                    if count == 0 || sent.send(chunk[..count].to_vec()).is_err() {
                        break;
                    }
                }
            });
            pair.master
                .resize(PtySize {
                    rows: 42,
                    cols: 100,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(45);
            let mut output = Vec::new();
            let mut entered = false;
            let mut sent_exit = false;
            let tail = b"LAURAL-1500-final";
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break Some(status.exit_code());
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                if let Ok(bytes) = received.recv_timeout(Duration::from_millis(50)) {
                    output.extend(bytes);
                    if let Some(pos) = output.windows(4).position(|s| s == b"\x1b[6n") {
                        writer.write_all(b"\x1b[1;1R").unwrap();
                        writer.flush().unwrap();
                        output.drain(..pos + 4);
                    }
                    if !entered
                        && output
                            .windows(4)
                            .any(|s| s == b"133;" || s == b"$ \x1b[" || s == b"PS C")
                    {
                        let script = match shell {
                            "cmd" => {
                                "for /L %i in (1,1,1500) do @echo LAURAL-%i-final-abcdefghijklmnopqrstuvwxyz\r"
                            }
                            "powershell" => {
                                "1..1500 | ForEach-Object { \"LAURAL-$_-final-abcdefghijklmnopqrstuvwxyz\" }\r"
                            }
                            _ => {
                                "for ((i=1;i<=1500;i++)); do printf 'LAURAL-%d-final-abcdefghijklmnopqrstuvwxyz\\n' \"$i\"; done\r"
                            }
                        };
                        output.clear();
                        writer.write_all(script.as_bytes()).unwrap();
                        writer.flush().unwrap();
                        entered = true;
                    }
                    if entered
                        && !sent_exit
                        && output.len() > 24_000
                        && output.windows(tail.len()).any(|part| part == tail)
                    {
                        writer.write_all(b"exit 37\r").unwrap();
                        writer.flush().unwrap();
                        sent_exit = true;
                    }
                }
            };
            assert_eq!(
                status,
                Some(37),
                "{shell}: prompt reconocido={entered}; bytes de salida={}",
                output.len()
            );
            println!(
                "{shell}: {} bytes, última línea recibida y cierre correcto",
                output.len()
            );
        }
    }
}
