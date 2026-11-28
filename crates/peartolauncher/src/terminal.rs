use crate::{workspace::wide, terminal_web::{self, Bridge, Command, SharedOutput}};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::Path,
    ptr::{null, null_mut},
    sync::{Arc, mpsc::{self, SyncSender}},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT},
    System::{Console::*, JobObjects::AssignProcessToJobObject, Pipes::CreatePipe, Threading::*},
};

pub struct Terminal {
    console: HPCON,
    process: HANDLE,
    input: Option<SyncSender<Command>>,
    web: Option<Bridge>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace;
    use peartolauncher::Profile;
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    #[test]
    fn text_terminal_accepts_input_and_records_output() {
        echo_with_terminal(false);
    }

    fn echo_with_terminal(conpty: bool) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(if conpty {
            "target/terminal-test"
        } else {
            "target/text-terminal-test"
        });
        crate::storage::setup(&root).unwrap();
        let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let profile = Profile {
            program: program.to_string_lossy().into_owned(),
            args: r#"-NoProfile -NonInteractive -Command "Write-Output ('reply-' + [Console]::ReadLine())""#.into(),
            cwd: root.to_string_lossy().into_owned(),
            terminal: true,
            conpty,
            ..Profile::default()
        };
        let process = workspace::spawn(&root, "terminal-test", &profile).unwrap();
        assert!(process.input("launcher-test\r".into()));
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let bytes = std::fs::read(root.join("Logs/terminal-test.log")).unwrap_or_default();
            let output = String::from_utf8_lossy(&bytes);
            if output.contains("reply-launcher-test") {
                break;
            }
            assert!(Instant::now() < deadline, "terminal output: {output}");
            std::thread::sleep(Duration::from_millis(70));
        }
    }

    #[test]
    fn pseudoconsole_accepts_input_and_records_output() {
        echo_with_terminal(true);
    }
}

impl Terminal {
    pub fn launch(
        program: &Path,
        args: &str,
        cwd: &Path,
        environment: &[(&str, OsString)],
        log: File,
        job: HANDLE,
        web_terminal: bool,
    ) -> io::Result<Self> {
        let (source, writer) = pipe()?;
        let (reader, sink) = pipe()?;
        let mut console = 0;
        let result = unsafe {
            CreatePseudoConsole(
                COORD { X: terminal_web::COLS as i16, Y: terminal_web::ROWS as i16 },
                source.as_raw_handle(),
                sink.as_raw_handle(),
                0,
                &mut console,
            )
        };
        if result < 0 {
            return Err(io::Error::from_raw_os_error(result));
        }
        // Drain output before launching the process. Forward the original VT bytes,
        // not the diagnostic log (which intentionally strips escape sequences).
        let output = web_terminal.then(|| Arc::new(SharedOutput::default()));
        let capture = output.clone();
        std::thread::spawn(move || record(reader, log, capture));
        let mut terminal = Self { console, process: null_mut(), input: None, web: None };
        let (sender, receiver) = mpsc::sync_channel::<Command>(256);
        if let Some(output) = output {
            terminal.web = Some(Bridge::start(output, sender.clone())?);
        }
        let mut env = environment.to_vec();
        if let Some(web) = &terminal.web {
            // Advertise a VT-capable terminal to the upstream Windows TUI.
            env.extend([
                ("TERM", "xterm-256color".into()),
                ("COLORTERM", "truecolor".into()),
                ("TERM_PROGRAM", "xterm.js".into()),
                ("WT_SESSION", web.session.clone().into()),
            ]);
        }
        // Atomic's full-screen TUI must see the actual WebView cell grid on
        // its first render. Resume the suspended process after the first fit.
        let (process, start_thread) = launch_in_console(program, args, cwd, &env, console, job, web_terminal)?;
        terminal.process = process;
        let start_thread = start_thread.map(|handle| handle as usize);
        drop(source);
        drop(sink);
        std::thread::spawn(move || {
            let mut writer = writer;
            let mut start_thread = start_thread;
            // Fallback for a WebView that does not finish initialization.
            let start_deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
            loop {
                let command = if start_thread.is_some() {
                    match receiver.recv_timeout(start_deadline.saturating_duration_since(std::time::Instant::now())) {
                        Ok(command) => command,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            resume_terminal(&mut start_thread);
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match receiver.recv() { Ok(command) => command, Err(_) => break }
                };
                match command {
                    Command::Input(bytes) => {
                        resume_terminal(&mut start_thread);
                        if writer.write_all(&bytes).is_err() { break; }
                    }
                    Command::Resize {cols,rows} => {
                        unsafe { ResizePseudoConsole(console, COORD {X: cols as i16,Y: rows as i16}); }
                        resume_terminal(&mut start_thread);
                    }
                }
            }
            if let Some(thread) = start_thread.take() { unsafe { CloseHandle(thread as HANDLE); } }
            drop(writer);
            // Serialize resize and close on the same worker.
            unsafe { ClosePseudoConsole(console); }
        });
        terminal.input = Some(sender);
        Ok(terminal)
    }
    pub fn web_url(&self) -> Option<&str> { self.web.as_ref().map(|b| b.url.as_str()) }
    pub fn input(&self, value: String) -> bool {
        self.input.as_ref().is_some_and(|sender| sender.try_send(Command::Input(value.into_bytes())).is_ok())
    }
    pub fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }
    pub fn handle(&self) -> HANDLE {
        self.process
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.web.take();
        let started = self.input.take().is_some();
        if !self.process.is_null() { unsafe { CloseHandle(self.process); } }
        // If the input worker started it owns the console. Otherwise clean up
        // a failed launch asynchronously while the output pipe is draining.
        if !started {
            let console = self.console;
            std::thread::spawn(move || unsafe { ClosePseudoConsole(console); });
        }
    }
}

fn pipe() -> io::Result<(File, File)> {
    unsafe {
        let (mut read, mut write) = (null_mut(), null_mut());
        if CreatePipe(&mut read, &mut write, null(), 0) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((File::from_raw_handle(read), File::from_raw_handle(write)))
    }
}

fn resume_terminal(thread: &mut Option<usize>) {
    if let Some(handle) = thread.take() {
        unsafe {
            ResumeThread(handle as HANDLE);
            CloseHandle(handle as HANDLE);
        }
    }
}

fn launch_in_console(
    program: &Path,
    args: &str,
    cwd: &Path,
    environment: &[(&str, OsString)],
    console: HPCON,
    job: HANDLE,
    defer_start: bool,
) -> io::Result<(HANDLE, Option<HANDLE>)> {
    let mut env: BTreeMap<OsString, OsString> = std::env::vars_os()
        .map(|(key, value)| (key.to_ascii_uppercase(), value))
        .collect();
    for (key, value) in environment {
        env.insert(
            OsString::from(key.to_ascii_uppercase()),
            value.as_os_str().into(),
        );
    }
    let mut env_block = Vec::new();
    for (mut key, value) in env {
        key.push("=");
        key.push(value);
        env_block.extend(wide(key));
    }
    env_block.push(0);
    let mut command = OsString::from("\"");
    command.push(program);
    command.push("\" ");
    command.push(args);
    let mut command = wide(command);
    let exe = wide(program);
    let cwd = wide(cwd);
    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut backing = vec![0usize; size.div_ceil(size_of::<usize>())];
        let attributes = backing.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(attributes, 1, 0, &mut size) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            if UpdateProcThreadAttribute(
                attributes,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                console as *const _,
                size_of::<HPCON>(),
                null_mut(),
                null(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
            // Null standard handles let ConHost populate them, even if the launcher was redirected.
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.lpAttributeList = attributes;
            let mut info = PROCESS_INFORMATION::default();
            if CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                null(),
                null(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_SUSPENDED,
                env_block.as_ptr().cast(),
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut info,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            if AssignProcessToJobObject(job, info.hProcess) == 0
                || (!defer_start && ResumeThread(info.hThread) == u32::MAX)
            {
                let error = io::Error::last_os_error();
                TerminateProcess(info.hProcess, 1);
                CloseHandle(info.hThread);
                CloseHandle(info.hProcess);
                return Err(error);
            }
            if defer_start {
                Ok((info.hProcess, Some(info.hThread)))
            } else {
                CloseHandle(info.hThread);
                Ok((info.hProcess, None))
            }
        })();
        DeleteProcThreadAttributeList(attributes);
        result
    }
}

fn record(mut reader: File, mut log: File, output: Option<Arc<SharedOutput>>) {
    enum State {
        Text,
        Escape,
        Sequence,
        Osc,
        OscEscape,
    }
    let mut state = State::Text;
    let mut bytes = [0u8; 4096];
    loop {
        let Ok(n) = reader.read(&mut bytes) else {
            break;
        };
        if n == 0 {
            break;
        }
        if let Some(output) = &output { output.append(&bytes[..n]); }
        let mut visible = Vec::with_capacity(n);
        for &byte in &bytes[..n] {
            state = match state {
                State::Text if byte == 27 => State::Escape,
                State::Text => {
                    if byte == b'\t' || byte == b'\n' || byte >= 32 {
                        visible.push(byte);
                    }
                    State::Text
                }
                State::Escape if byte == b'[' => State::Sequence,
                State::Escape if byte == b']' => State::Osc,
                State::Escape => State::Text,
                State::Sequence if (0x40..=0x7e).contains(&byte) => State::Text,
                State::Sequence => State::Sequence,
                State::Osc if byte == 7 => State::Text,
                State::Osc if byte == 27 => State::OscEscape,
                State::Osc => State::Osc,
                State::OscEscape if byte == b'\\' => State::Text,
                State::OscEscape => State::Osc,
            };
        }
        let _ = log.write_all(&visible);
    }
}

