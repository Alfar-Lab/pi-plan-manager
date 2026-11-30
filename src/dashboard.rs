use crate::{cli::Options, graph::Schedule};
use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::Path,
    time::Duration,
};
use tiny_http::{Header, Method, Response, Server, StatusCode};

const INDEX: &str = include_str!("../panel/index.html");
const METADATA_JS: &str = include_str!("../panel/metadata.js");
const APP_JS: &str = include_str!("../panel/app.js");
const TAILWIND_JS: &str = include_str!("../panel/tailwind.js");
const STANDALONE_DATA_JS: &str = r#"window.PpmStandalone = true;
window.PpmData = {
 loadDashboard: async () => (await fetch("/api/tasks", { cache: "no-store" })).json(),
 migrateFormat: async (projectPath, plan) => {
  const response = await fetch("/api/migrate_format?project=" + encodeURIComponent(projectPath) + "&plan=" + encodeURIComponent(plan), { method: "POST", headers: { "X-PPM-Action": "1" } });
  const body = await response.json();
  if (!response.ok) throw new Error(body.error || "HTTP " + response.status);
  return body;
 },
};
"#;

pub(crate) fn run(op: &str, options: &Options<'_>) -> Result<(String, u8), String> {
    let port = parse_port(options.has("port").then(|| options.get("port")))?;
    match op {
        "check_dashboard" => Ok(check_dashboard(port)),
        "dashboard_serve" => serve(options, port).map(|output| (output, 0)),
        _ => Err(format!("unknown dashboard operation: {op}")),
    }
}

fn parse_port(port: Option<&str>) -> Result<u16, String> {
    let Some(port) = port else { return Ok(4173) };
    if port.bytes().all(|byte| byte.is_ascii_digit()) {
        if let Ok(value @ 1..) = port.parse::<u16>() {
            return Ok(value);
        }
    }
    Err("port must be between 1 and 65535".into())
}

fn serve(options: &Options<'_>, port: u16) -> Result<String, String> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|error| {
        if error.kind() == ErrorKind::AddrInUse {
            format!("dashboard failed to start: port {port} is already in use. Run `ppm check_dashboard --port {port}`: if it reports running, reuse it; otherwise pick another --port")
        } else {
            format!("dashboard failed to start: {error}")
        }
    })?;
    let server = Server::from_listener(listener, None)
        .map_err(|error| format!("dashboard failed to start: {error}"))?;
    let startup = format!("Dashboard available at http://127.0.0.1:{port}/task.html\n");
    print!("{startup}");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    for request in server.incoming_requests() {
        let mut hosts = request
            .headers()
            .iter()
            .filter(|header| header.field.equiv("Host"));
        let valid_host = hosts.next().is_some_and(|header| {
            allowed
                .iter()
                .any(|valid| valid.eq_ignore_ascii_case(header.value.as_str()))
        }) && hosts.next().is_none();
        if !valid_host {
            respond(
                request,
                403,
                "application/json; charset=utf-8",
                r#"{"error":"Forbidden host"}"#,
            );
            continue;
        }
        let method = request.method().clone();
        let target = request.url().to_owned();
        let (route, query) = target.split_once('?').unwrap_or((&target, ""));
        if method == Method::Post && route == "/api/migrate_format" {
            let header_ok = request
                .headers()
                .iter()
                .any(|h| h.field.equiv("X-PPM-Action") && h.value.as_str() == "1");
            let cross_site = request
                .headers()
                .iter()
                .any(|h| h.field.equiv("Sec-Fetch-Site") && h.value.as_str() == "cross-site");
            if !header_ok || cross_site {
                respond(
                    request,
                    403,
                    "application/json; charset=utf-8",
                    r#"{"error":"Forbidden"}"#,
                );
                continue;
            }
            let params = query_pairs(query);
            let projects = match dashboard_projects(options) {
                Ok(projects) => projects,
                Err(error) => {
                    json_response(request, 500, &json!({"error":error}));
                    continue;
                }
            };
            let project = projects
                .iter()
                .find(|project| params.get("project").is_some_and(|path| path == &project.1));
            let Some((_, project)) = project else {
                json_response(request, 404, &json!({"error":"project not found"}));
                continue;
            };
            match crate::phase::migrate_plan(
                Path::new(project),
                params.get("plan").map(String::as_str).unwrap_or(""),
                false,
            ) {
                Ok(body) => json_response(request, 200, &body),
                Err(error) => json_response(request, 400, &json!({"error":error})),
            }
            continue;
        }
        if method != Method::Get {
            json_response(request, 405, &json!({"error":"Method not allowed"}));
            continue;
        }
        match route {
            "/api/tasks" => match dashboard_data(options) {
                Ok(data) => json_response(request, 200, &data),
                Err(error) => json_response(request, 500, &json!({"error":error})),
            },
            "/" | "/index.html" | "/task.html" => {
                respond(request, 200, "text/html; charset=utf-8", INDEX)
            }
            "/metadata.js" => respond(
                request,
                200,
                "application/javascript; charset=utf-8",
                METADATA_JS,
            ),
            "/ppm-data.js" => respond(
                request,
                200,
                "application/javascript; charset=utf-8",
                STANDALONE_DATA_JS,
            ),
            "/app.js" => respond(
                request,
                200,
                "application/javascript; charset=utf-8",
                APP_JS,
            ),
            "/tailwind.js" => respond(
                request,
                200,
                "application/javascript; charset=utf-8",
                TAILWIND_JS,
            ),
            _ => json_response(request, 404, &json!({"error":"Not found"})),
        }
    }
    Ok(String::new())
}

fn respond(request: tiny_http::Request, status: u16, content_type: &str, body: &str) {
    let header = Header::from_bytes("Content-Type", content_type).expect("static header");
    let cache = Header::from_bytes("Cache-Control", "no-store").expect("static header");
    let response = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(header)
        .with_header(cache);
    let _ = request.respond(response);
}

fn json_response(request: tiny_http::Request, status: u16, value: &Value) {
    respond(
        request,
        status,
        "application/json; charset=utf-8",
        &value.to_string(),
    );
}

fn dashboard_projects(options: &Options<'_>) -> Result<Vec<(String, String)>, String> {
    if !options.get("project").is_empty() {
        let path = crate::project_root(options.get("project"))?;
        return Ok(vec![(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path.to_string_lossy().into_owned(),
        )]);
    }
    crate::setup::registered_projects().map(|projects| {
        projects
            .into_iter()
            .filter(|(_, root)| root.join(".ppm").exists())
            .map(|(name, root)| (name, root.to_string_lossy().into_owned()))
            .collect()
    })
}

fn dashboard_data(options: &Options<'_>) -> Result<Value, String> {
    let projects = dashboard_projects(options)?
        .into_iter()
        .map(|(name, path)| read_project(&name, &path))
        .collect::<Vec<_>>();
    Ok(
        json!({"generatedAt": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "projects": projects}),
    )
}

fn read_project(name: &str, path: &str) -> Value {
    let root = Path::new(path).join(".ppm");
    let mut plans = Vec::new();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) => {
            return json!({"id":path,"name":name,"path":path,"plans":[],"error":error.to_string()})
        }
    };
    let mut dirs = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|ty| ty.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|plan| crate::safe_name(plan, b"._-"))
        .collect::<Vec<_>>();
    dirs.sort_by(|a, b| crate::compare_ascii_names(a, b));
    for plan in dirs {
        plans.push(read_plan(Path::new(path), &plan));
    }
    json!({"id":path,"name":name,"path":path,"plans":plans})
}

fn read_plan(project: &Path, name: &str) -> Value {
    let root = project.join(".ppm").join(name);
    let mut errors = Vec::<String>::new();
    let mut metadata_valid = true;
    let metadata = match crate::setup::read_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) => {
            errors.push(error);
            metadata_valid = false;
            None
        }
    };
    let mut file_path = root.join("metadata.json");
    let mut content = String::new();
    let (created, updated) = if let Some(meta) = &metadata {
        (
            meta.get("created-at").cloned().unwrap_or(Value::Null),
            meta.get("updated-at").cloned().unwrap_or(Value::Null),
        )
    } else if metadata_valid {
        file_path = root.join("plan.md");
        let mut pieces = Vec::new();
        let mut dates = (Value::Null, Value::Null);
        for doc in [
            "plan.md",
            "plan.objective.md",
            "plan.constraint_invariant.md",
            "plan.approach.md",
            "plan.risk.md",
        ] {
            match fs::read_to_string(root.join(doc)) {
                Ok(text) => {
                    if doc == "plan.md" {
                        dates = (md_value(&text, "Created"), md_value(&text, "Last updated"));
                        pieces.push(text.trim_end().to_owned());
                    } else {
                        pieces.push(format!("\n---\n<!-- {doc} -->\n\n{}", text.trim_end()));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => errors.push(format!("{doc}: {error}")),
            }
        }
        if !pieces.is_empty() {
            content = format!("{}\n", pieces.join("\n"));
        }
        dates
    } else {
        (Value::Null, Value::Null)
    };
    let names = match crate::phase_names(&root) {
        Ok(names) => names,
        Err(error) => {
            errors.push(format!("tasks: {error}"));
            Vec::new()
        }
    };
    let mut phases = Vec::new();
    let mut legacy_tasks = 0;
    for phase_name in names {
        match crate::phase::read_raw(&root, &phase_name) {
            Ok((raw, legacy)) => {
                legacy_tasks += legacy.len();
                let phase = crate::phase::analyze(&raw, &phase_name, legacy.len());
                let (lint_errors, warnings) = crate::validate::lint_phase(&phase);
                let schedule = Schedule::new(&phase.tasks);
                let mut waves = serde_json::Map::new();
                for (index, wave) in schedule.waves.iter().enumerate() {
                    for &task_idx in wave {
                        waves.insert(phase.tasks[task_idx].id.clone(), json!(index + 1));
                    }
                }
                let critical = schedule.critical_path(&phase.tasks);
                let title = raw
                    .get("title")
                    .filter(|title| crate::js_truthy(title))
                    .cloned()
                    .unwrap_or_else(|| json!(phase_name));
                phases.push(json!({"name":phase_name,"title":title,"filePath":root.join("tasks").join(format!("{phase_name}.json")),"tasks":raw["tasks"],"errors":lint_errors,"warnings":warnings,"wave":waves,"criticalPath":critical}));
            }
            Err(error) => errors.push(format!("{phase_name}: {error}")),
        }
    }
    json!({"name":name,"title":metadata.as_ref().and_then(|m|m.get("title")).cloned().unwrap_or(json!(name)),"filePath":file_path,"content":content,"metadata":metadata,"createdAt":created,"lastUpdated":updated,"phases":phases,"errors":errors,"legacyTasks":legacy_tasks})
}

fn md_value(text: &str, label: &str) -> Value {
    text.lines()
        .find_map(|line| {
            let (key, value) = line.trim().split_once(':')?;
            key.eq_ignore_ascii_case(label).then(|| {
                if value.trim().is_empty() {
                    Value::Null
                } else {
                    json!(value.trim())
                }
            })
        })
        .unwrap_or(Value::Null)
}

fn query_pairs(query: &str) -> std::collections::HashMap<String, String> {
    query
        .split('&')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            Some((url_decode(key)?, url_decode(value)?))
        })
        .collect()
}

fn url_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                decoded.push(
                    u8::from_str_radix(std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?, 16)
                        .ok()?,
                );
                index += 3;
            }
            b'%' => return None,
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).ok()
}

fn check_dashboard(port: u16) -> (String, u8) {
    let url = format!("http://127.0.0.1:{port}/api/tasks");
    let page = format!("http://127.0.0.1:{port}/task.html");
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = match TcpStream::connect_timeout(&address, Duration::from_secs(2)) {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            return (format!("Dashboard not running: {page}\nStart with: ppm dashboard_serve --port {port}\n"), 1);
        }
        Err(error) => return (format!("Dashboard check failed: {url} ({error})\n"), 1),
    };
    let mut read_response = || {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        // HTTP/1.0 with Connection: close avoids chunked transfer from our server.
        write!(
            stream,
            "GET /api/tasks HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        )?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        Ok::<_, std::io::Error>(response)
    };
    let response = match read_response() {
        Ok(response) => response,
        Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
            return (
                format!("Dashboard unhealthy: {url} did not respond within 2s\n"),
                2,
            );
        }
        Err(error) => return (format!("Dashboard check failed: {url} ({error})\n"), 1),
    };
    let Some(split) = response.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
        return (
            format!("Dashboard check failed: {url} (invalid HTTP response)\n"),
            1,
        );
    };
    let headers = String::from_utf8_lossy(&response[..split]);
    let body = &response[split + 4..];
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("0");
    if status != "200" {
        return (
            format!("Dashboard unhealthy: {url} returned HTTP {status}\n"),
            2,
        );
    }
    let Ok(data) = serde_json::from_slice::<Value>(body) else {
        return (
            format!("Dashboard unhealthy: {url} returned non-JSON payload\n"),
            2,
        );
    };
    let projects = data
        .get("projects")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let plans = data
        .get("projects")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|p| p.get("plans").and_then(Value::as_array).map_or(0, Vec::len))
        .sum::<usize>();
    (
        format!("Dashboard running: {page}\nProjects: {projects}; Plans: {plans}\n"),
        0,
    )
}
