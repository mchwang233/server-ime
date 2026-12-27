// SPDX-License-Identifier: GPL-3.0-or-later
//! Supervisor for the owned daemon and the single native UI/engine process.
use crate::Result;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    env,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread::sleep,
    time::{Duration, Instant},
};
pub struct Args {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub command: String,
    pub rest: Vec<String>,
    pub managed: bool,
}
pub(crate) fn home_dir() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    for dir in exe.ancestors().skip(1) {
        if dir
            .join("engine/vendor/libime/lib/libsime_libime.so")
            .exists()
        {
            return Ok(dir.into());
        }
    }
    Err("Missing engine/vendor assets beside server-ime".into())
}
fn path(name: &str, default: PathBuf) -> PathBuf {
    env::var_os(name)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or(default)
}
impl Args {
    pub fn parse() -> Result<Self> {
        let home = path("HOME", ".".into());
        let mut config = path(
            "SERVER_IME_CONFIG",
            path("XDG_CONFIG_HOME", home.join(".config")).join("server-ime/settings.json"),
        );
        let mut data = path(
            "SERVER_IME_DATA",
            path("XDG_DATA_HOME", home.join(".local/share")).join("server-ime"),
        );
        let mut state = None;
        let mut args = env::args().skip(1);
        let command = if env::args_os().next().is_some_and(|arg| {
            Path::new(&arg)
                .file_name()
                .is_some_and(|f| f == "server-ime-engine")
        }) {
            "engine".into()
        } else {
            loop {
                let Some(k) = args.next() else {
                    break "help".into();
                };
                let mut arg = || args.next().map(PathBuf::from).ok_or("Missing path");
                match k.as_str() {
                    "--config" => config = arg()?,
                    "--data-dir" => data = arg()?,
                    "--state-dir" => state = Some(arg()?),
                    _ => break k,
                }
            }
        };
        let rest: Vec<_> = args.collect();
        let managed = rest.iter().any(|x| x == "--managed-ibus");
        let cwd = env::current_dir()?;
        Ok(Self {
            home: home_dir()?,
            state: cwd.join(state.unwrap_or_else(|| data.join("run"))),
            config: cwd.join(config),
            data: cwd.join(data),
            command,
            rest,
            managed,
        })
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.state.join(name)
    }
    fn cmd(&self, verb: &str) -> Result<Command> {
        let mut cmd = Command::new(env::current_exe()?);
        cmd.arg("--state-dir")
            .arg(&self.state)
            .arg("--config")
            .arg(&self.config)
            .arg("--data-dir")
            .arg(&self.data)
            .arg(verb);
        Ok(cmd)
    }
    fn directory(&self) -> Result<()> {
        fs::create_dir_all(&self.state)?;
        let meta = self.state.symlink_metadata()?;
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o022 != 0 {
            return Err("Choose a private, user-owned --state-dir".into());
        }
        if self.file("control").as_os_str().len() >= 104 {
            return Err("State path too long for Unix socket".into());
        }
        Ok(())
    }
    fn log(&self, name: &str) -> io::Result<File> {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .append(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.file(name))
    }
    fn request(&self, op: &str) -> Result<Value> {
        let mut conn = UnixStream::connect(self.file("control"))?;
        conn.set_read_timeout(Some(Duration::from_secs(5)))?;
        writeln!(conn, "{}", json!({"op":op}))?;
        let mut line = String::new();
        BufReader::new(conn.take(65536)).read_line(&mut line)?;
        Ok(serde_json::from_str(&line)?)
    }
    pub fn environment(&self) -> Result<()> {
        let status = self.request("status")?;
        if status["state"] != "running" {
            return Err("Service unavailable".into());
        }
        for k in CLIENT_ENV {
            if let Some(v) = status["env"][*k].as_str() {
                env::set_var(k, v);
            }
        }
        env::remove_var("IBUS_USE_PORTAL");
        Ok(())
    }
    pub fn status(&self, stop: bool) -> Result<Value> {
        if let Ok(mut reply) = self.request(if stop { "stop" } else { "status" }) {
            if !stop {
                reply.as_object_mut().unwrap().remove("env");
                return Ok(reply);
            }
            wait(15, || Ok(!self.file("control").exists()))?;
        }
        let mut status = fs::read(self.file("status.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .unwrap_or_else(|| json!({"state":"stopped"}));
        if matches!(
            status["state"].as_str(),
            Some("running" | "starting" | "recovering")
        ) {
            status["state"] = json!("unreachable")
        }
        Ok(status)
    }
    pub fn start(&self) -> Result<Value> {
        self.directory()?;
        if self.request("status").is_ok() {
            return Err("Already running".into());
        }
        let mut cmd = self.cmd("run")?;
        if self.managed {
            cmd.arg("--managed-ibus");
        }
        let log = self.log("supervisor.log")?;
        cmd.stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = Owned(cmd.spawn()?);
        wait(40, || {
            if child.0.try_wait()?.is_some() {
                return Err("Startup failed, see supervisor.log".into());
            }
            Ok(self
                .request("status")
                .is_ok_and(|s| s["state"] == "running" && s["pid"] == child.0.id()))
        })?;
        std::mem::forget(child);
        self.status(false)
    }
    fn child(&self, cmd: &mut Command, name: &str) -> Result<Owned> {
        let log = self.log(&format!("{name}.log"))?;
        let parent = std::process::id();
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0
                    || libc::getppid() as u32 != parent
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Owned(
            cmd.stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .spawn()?,
        ))
    }
    fn daemon(&self) -> Result<Owned> {
        let file = self.file("ibus-address");
        remove(&file)?;
        env::remove_var("IBUS_ADDRESS");
        env::set_var("IBUS_ADDRESS_FILE", &file);
        fs::create_dir_all(self.file("components"))?;
        env::set_var("IBUS_COMPONENT_PATH", self.file("components"));
        env::set_var("SERVER_IME_MANAGED_IBUS", "1");
        let mut daemon = self.child(
            Command::new("ibus-daemon")
                .args([
                    "--single",
                    "--panel=disable",
                    "--config=disable",
                    "--emoji-extension=disable",
                    "--cache=none",
                ])
                .arg(format!("--address=unix:tmpdir={}", self.state.display())),
            "ibus",
        )?;
        wait(12, || {
            if daemon.0.try_wait()?.is_some() {
                return Err("ibus-daemon failed".into());
            }
            let raw = fs::read_to_string(&file).unwrap_or_default();
            if let Some(address) = raw
                .lines()
                .find_map(|line| line.strip_prefix("IBUS_ADDRESS="))
                .filter(|s| !s.is_empty())
            {
                env::set_var("IBUS_ADDRESS", address);
                return Ok(true);
            }
            Ok(false)
        })?;
        Ok(daemon)
    }
    fn service(&self) -> Result<Owned> {
        let ready = self.file("service.ready");
        remove(&ready)?;
        let mut worker = self.child(&mut self.cmd("_service")?, "service")?;
        wait(20, || {
            if worker.0.try_wait()?.is_some() {
                return Err("Service startup failed, see service.log".into());
            }
            Ok(ready.is_file())
        })?;
        Ok(worker)
    }
    fn save(&self, status: &Value) -> Result<()> {
        let tmp = self.file("status.new");
        let mut file = File::create_new(&tmp)?;
        writeln!(file, "{status}")?;
        fs::rename(tmp, self.file("status.json"))?;
        Ok(())
    }
    pub fn run(&self) -> Result<()> {
        self.directory()?;
        if !present("DISPLAY") || !present("DBUS_SESSION_BUS_ADDRESS") {
            return Err("An explicit X11 and D-Bus session is required".into());
        }
        if !self.managed && !present("IBUS_ADDRESS") {
            return Err("Set IBUS_ADDRESS or pass --managed-ibus".into());
        }
        use std::os::fd::AsRawFd;
        let lock = self.log("lock")?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_NB | libc::LOCK_EX) } != 0 {
            return Err("Already running".into());
        }
        let path = self.file("control");
        if let Ok(meta) = path.symlink_metadata() {
            if !meta.file_type().is_socket() {
                return Err("Invalid control file".into());
            }
            remove(&path)?;
        }
        let socket = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        socket.set_nonblocking(true)?;
        remove(&self.file("status.new"))?;
        for (k, v) in [
            ("GTK_IM_MODULE", "ibus"),
            ("QT_IM_MODULE", "ibus"),
            ("XMODIFIERS", "@im=ibus"),
            ("GTK_USE_PORTAL", "0"),
        ] {
            env::set_var(k, v);
        }
        env::remove_var("IBUS_USE_PORTAL");
        unsafe {
            for s in [libc::SIGTERM, libc::SIGINT] {
                libc::signal(s, stop as libc::sighandler_t);
            }
        }
        let mut status = json!({"state":"starting","pid":std::process::id(),"children":{},"restarts":{"service":0,"panel":0,"ibus":0},
            "managed_ibus":self.managed,"config":self.config,"data_dir":self.data,"session":"explicit","error":null,
            "runtime":"rust","version":env!("CARGO_PKG_VERSION")});
        self.save(&status)?;
        let previous = if !self.managed {
            Command::new("ibus")
                .arg("engine")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        } else {
            None
        };
        status["previous_engine"] = json!(previous);
        let result = (|| -> Result<()> {
            let mut daemon = if self.managed {
                Some(self.daemon()?)
            } else {
                None
            };
            let mut failures = VecDeque::new();
            'restart: loop {
                let mut service = self.service()?;
                status["children"] = json!({"service":service.0.id()});
                if let Some(d) = &daemon {
                    status["children"]["ibus"] = json!(d.0.id());
                }
                status["state"] = json!("running");
                self.save(&status)?;
                while !STOP.load(Ordering::Relaxed) {
                    let mut pollfd = libc::pollfd {
                        fd: socket.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    unsafe {
                        libc::poll(&mut pollfd, 1, 200);
                    }
                    if let Ok((mut conn, _)) = socket.accept() {
                        conn.set_read_timeout(Some(Duration::from_secs(1)))?;
                        conn.set_write_timeout(Some(Duration::from_secs(1)))?;
                        let mut line = String::new();
                        if BufReader::new((&conn).take(4096))
                            .read_line(&mut line)
                            .is_ok()
                        {
                            if let Ok(r) = serde_json::from_str::<Value>(&line) {
                                if matches!(r["op"].as_str(), Some("stop" | "status")) {
                                    let mut reply = status.clone();
                                    let mut e = json!({});
                                    for k in CLIENT_ENV {
                                        if let Ok(val) = env::var(k) {
                                            e[*k] = json!(val)
                                        }
                                    }
                                    reply["env"] = e;
                                    let _ = writeln!(conn, "{reply}");
                                    if r["op"] == "stop" {
                                        break 'restart;
                                    }
                                }
                            }
                        }
                    }
                    let lost = if let Some(d) = &mut daemon {
                        d.0.try_wait()?.is_some()
                    } else {
                        false
                    };
                    if lost || service.0.try_wait()?.is_some() {
                        let name = if lost { "ibus" } else { "service" };
                        let now = Instant::now();
                        failures.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
                        if failures.len() >= 3 {
                            return Err("Worker recovery limit exceeded".into());
                        }
                        failures.push_back(now);
                        status["state"] = json!("recovering");
                        status["restarts"][name] =
                            json!(status["restarts"][name].as_u64().unwrap() + 1);
                        self.save(&status)?;
                        drop(service);
                        if lost {
                            daemon = Some(self.daemon()?);
                        }
                        continue 'restart;
                    }
                }
                break;
            }
            Ok(())
        })();
        if let Some(engine) = previous.filter(|v| !v.is_empty() && v != "server-ime") {
            status["previous_engine_restored"] = json!(Command::new("ibus")
                .args(["engine", &engine])
                .status()
                .is_ok_and(|s| s.success()));
        }
        status["children"] = json!({});
        status["state"] = json!(if result.is_ok() { "stopped" } else { "failed" });
        if let Err(e) = &result {
            status["error"] = json!(e.to_string())
        }
        self.save(&status)?;
        remove(&path)?;
        result
    }
}
const CLIENT_ENV: &[&str] = &[
    "DISPLAY",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "IBUS_ADDRESS",
    "IBUS_ADDRESS_FILE",
    "GTK_IM_MODULE",
    "QT_IM_MODULE",
    "XMODIFIERS",
    "GTK_USE_PORTAL",
];
static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed)
}
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
fn wait(secs: u64, mut ready: impl FnMut() -> Result<bool>) -> Result<()> {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until && !STOP.load(Ordering::Relaxed) {
        if ready()? {
            return Ok(());
        }
        sleep(Duration::from_millis(40));
    }
    Err("Startup or shutdown timed out".into())
}
struct Owned(Child);
impl Drop for Owned {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_some() {
            return;
        }
        unsafe {
            libc::kill(self.0.id() as i32, libc::SIGTERM);
        }
        for _ in 0..100 {
            if self.0.try_wait().ok().flatten().is_some() {
                return;
            }
            sleep(Duration::from_millis(40));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn present(k: &str) -> bool {
    env::var_os(k).is_some_and(|s| !s.is_empty())
}
