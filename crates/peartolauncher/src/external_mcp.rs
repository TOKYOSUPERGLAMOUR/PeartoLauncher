//! Central, explicitly enabled external MCP registrations. No automatic downloads.
use peartolauncher::{Config, ExternalMcp};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, path::{Path,PathBuf}, sync::mpsc};

mod session;
pub(crate) use session::Connection;
pub const PREFIX: &str = "ai-launcher-ext-";
pub const BLENDER_SOURCE: &str = "https://www.blender.org/lab/mcp-server/";
pub const UNREAL_SOURCE: &str = "https://dev.epicgames.com/documentation/unreal-engine/unreal-mcp-in-unreal-editor";
pub const ARTCRAFT_SOURCE: &str = "https://www.getartcraft.com/apps";
pub const UNREAL_URL: &str = "http://127.0.0.1:8000/mcp";
const LIMIT: usize = 64;

pub fn valid_name(name:&str)->bool {
    let b=name.as_bytes(); !b.is_empty() && b.len()<=16 && b[0].is_ascii_alphanumeric() && b[b.len()-1].is_ascii_alphanumeric() && b.iter().all(|c|c.is_ascii_lowercase()||c.is_ascii_digit()||*c==b'-')
}
fn executable(value:&str)->Result<PathBuf,String>{
    let p=Path::new(value);
    let exe = if p.is_absolute() { p.to_owned() } else {
        if p.components().count()!=1 || value.is_empty() {return Err("Usa il percorso assoluto di un eseguibile MCP".into());}
        let name=if p.extension().is_some(){value.to_owned()}else{format!("{value}.exe")};
        std::env::var_os("PATH").into_iter().flat_map(|v|std::env::split_paths(&v).collect::<Vec<_>>()).map(|d|d.join(&name)).find(|p|p.is_absolute()&&p.is_file()).ok_or("Eseguibile MCP non trovato nel PATH: usa il percorso assoluto")?
    };
    if !exe.is_file() || !exe.extension().is_some_and(|v|v.eq_ignore_ascii_case("exe")) {return Err("Seleziona un eseguibile .exe esistente (non uno script shell)".into());}
    Ok(exe)
}
pub fn validate(name:&str, spec:&ExternalMcp)->Result<(),String>{
    if !valid_name(name){return Err("Nome MCP: 1–16 lettere minuscole, numeri o trattini".into());}
    if spec.args.len()>128 || spec.args.iter().any(|a|a.len()>8192||a.contains('\0')){return Err("Argomenti MCP non validi".into());}
    if !spec.blender_exe.is_empty() {
        let path = Path::new(&spec.blender_exe);
        if name != "blender" || !spec.url.is_empty() || !path.is_absolute() ||
            !path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("blender.exe")) || !path.is_file() {
            return Err("Percorso Blender non valido".into());
        }
    }
    if !spec.url.is_empty(){
        let url=url::Url::parse(&spec.url).map_err(|_|"URL MCP non valido")?;
        if url.scheme()!="http" || !matches!(url.host_str(),Some("127.0.0.1"|"[::1]")) || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() || url.query().is_some() || url.port().is_none(){return Err("MCP HTTP: usa http://127.0.0.1:porta/percorso (oppure [::1]), senza credenziali".into());}
        if !spec.command.is_empty() || !spec.args.is_empty() || !spec.cwd.is_empty(){return Err("HTTP e STDIO sono alternativi".into());}
    }else{
        if !Path::new(&spec.command).is_absolute(){return Err("Percorso eseguibile MCP non assoluto".into());}
        executable(&spec.command)?;
        if !spec.cwd.is_empty() && (!Path::new(&spec.cwd).is_absolute() || !Path::new(&spec.cwd).is_dir()){return Err("Cartella di lavoro MCP non valida".into());}
    }
    Ok(())
}
pub fn blender_in(folder:&Path)->Result<PathBuf,String>{
    let exe=folder.join("blender.exe");
    if !folder.is_absolute() || !exe.is_file(){return Err("Seleziona la cartella che contiene blender.exe (Blender 5.1 o successivo).".into());}
    Ok(exe)
}
pub fn unreal()->ExternalMcp{ExternalMcp{url:UNREAL_URL.into(),..ExternalMcp::default()}}

/// Read only the Editor's HTTP registration from a shared .mcp.json.
pub fn import_unreal(path: &Path) -> Result<ExternalMcp, String> {
    let rows = read_import_rows(path)?;
    let row = rows.get("unreal-mcp").and_then(Value::as_object)
        .ok_or("Nel JSON dell’Editor manca il server unreal-mcp")?;
    let kind = row.get("type").and_then(Value::as_str);
    if row.contains_key("type") && !matches!(kind, Some("http" | "streamable-http" | "streamable_http")) {
        return Err("Unreal MCP richiede il trasporto HTTP locale".into());
    }
    if row.keys().any(|key| !matches!(key.as_str(), "type" | "url")) {
        return Err("Usa la voce HTTP di Unreal MCP generata dall’Editor, senza parametri aggiuntivi".into());
    }
    let url = row.get("url").and_then(Value::as_str).filter(|url| !url.is_empty())
        .ok_or("Nel JSON dell’Editor manca l’URL di Unreal MCP")?;
    let spec = ExternalMcp { url: url.to_owned(), ..Default::default() };
    validate("unreal-mcp", &spec)?;
    Ok(spec)
}
pub fn cli(path:&Path, artcraft:bool)->Result<(String,ExternalMcp),String>{
    let stem=path.file_stem().and_then(|s|s.to_str()).ok_or("Nome eseguibile non valido")?.to_ascii_lowercase();
    let name=if artcraft{stem.strip_suffix("-cli").ok_or("Seleziona la CLI ArtCraft, non l'app grafica")?.to_owned()}else{if stem!="blender-mcp"{return Err("Seleziona blender-mcp.exe oppure importa il JSON ufficiale con uv".into());} "blender".into()};
    let spec=ExternalMcp{command:path.to_string_lossy().into_owned(),args:if artcraft{vec!["mcp".into()]}else{vec![]},..ExternalMcp::default()};
    validate(&name,&spec)?;Ok((name,spec))
}
/// The official Blender Lab setup runs blender-mcp via uv in its Python project.
pub fn blender_uv(project:&Path)->Result<(String,ExternalMcp),String>{
    if project.file_name().and_then(|v|v.to_str())!=Some("pyproject.toml")||!project.is_file(){return Err("Seleziona il pyproject.toml del server MCP Blender".into());}
    let dir=project.parent().ok_or("Cartella server Blender assente")?;
    let uv=executable("uv")?;
    let spec=ExternalMcp{command:uv.to_string_lossy().into_owned(),args:vec!["run".into(),"--directory".into(),dir.to_string_lossy().into_owned(),"blender-mcp".into()],..ExternalMcp::default()};
    validate("blender",&spec)?;Ok(("blender".into(),spec))
}
/// ArtCraft links use a CLI executable and its native MCP subcommand.
pub fn is_artcraft(name: &str, spec: &ExternalMcp) -> bool {
    name != "blender" && name != "unreal-mcp" && spec.url.is_empty()
        && Path::new(&spec.command).file_stem().and_then(|s| s.to_str())
            .is_some_and(|stem| stem.to_ascii_lowercase() == format!("{name}-cli"))
        && spec.args.first().is_some_and(|arg| arg == "mcp")
}
/// Registry entries owned by each external MCP catalog card (including disabled ones).
pub fn card_servers(config:&Config,id:&str)->Vec<String>{
    config.external_mcp.iter().filter(|(name,spec)|match id {
        "blender-mcp"=>name.as_str()=="blender",
        "unreal-mcp"=>name.as_str()=="unreal-mcp",
        "artcraft-suite"=>is_artcraft(name,spec),
        _=>false,
    }).map(|(name,_)|name.clone()).collect()
}
/// Detect only known, exact CLI filenames in common ArtCraft installation roots.
/// Detection is not installation, does not execute binaries and never enables a server.
pub fn detect_artcraft()->BTreeMap<String,ExternalMcp>{
    const APPS:&[(&str,&str)]=&[("PhotoCraft","photocraft"),("VectorCraft","vectorcraft"),("FilmCraft","filmcraft"),("LightCraft","lightcraft"),("PdfCraft","pdfcraft"),("EffectCraft","effectcraft"),("AniCraft","anicraft"),("DesignCraft","designcraft"),("FigCraft","figcraft"),("TextureCraft","texturecraft"),("MaterialCraft","materialcraft"),("SoundCraft","soundcraft"),("WordCraft","wordcraft"),("DeckCraft","deckcraft"),("CADCraft","cadcraft"),("GridCraft","gridcraft"),("Craft Anything","craft-anything")];
    let mut roots=Vec::new();
    if let Some(path)=std::env::var_os("LOCALAPPDATA"){roots.push(PathBuf::from(path).join("Programs/ArtCraft"));}
    for key in ["ProgramFiles","ProgramFiles(x86)"]{if let Some(path)=std::env::var_os(key){roots.push(PathBuf::from(path).join("ArtCraft"));}}
    let mut out=BTreeMap::new();
    for (display,id) in APPS{
        let filename=format!("{id}-cli.exe");
        let mut candidates=roots.iter().flat_map(|r|[r.join(display).join(&filename),r.join(id).join(&filename),r.join(display).join("bin").join(&filename),r.join(id).join("bin").join(&filename)]);
        if let Some(path)=candidates.find(|p|p.is_file()).or_else(||executable(&filename).ok()){
            if let Ok((name,spec))=cli(&path,true){out.insert(name,spec);}
        }
    }
    out
}
/// Import standard mcpServers JSON. Resolve executable paths once, never use shell.
/// Credentials/remote endpoints are deliberately unsupported in this first registry.
fn read_import_rows(path: &Path) -> Result<serde_json::Map<String, Value>, String> {
    let mut b=Vec::new();fs::File::open(path).map_err(|e|e.to_string())?.take(256*1024+1).read_to_end(&mut b).map_err(|e|e.to_string())?;
    if b.len()>256*1024{return Err("JSON MCP troppo grande".into());}
    let mut v:Value=serde_json::from_slice(b.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&b)).map_err(|e|e.to_string())?;
    let Some(Value::Object(rows)) = v.as_object_mut().and_then(|object| object.remove("mcpServers")) else {
        return Err("Atteso un oggetto mcpServers".into());
    };
    if rows.is_empty()||rows.len()>LIMIT{return Err("Numero server MCP non valido".into());}
    Ok(rows)
}
pub fn import(path:&Path)->Result<BTreeMap<String,ExternalMcp>,String>{
    let rows = read_import_rows(path)?;
    let mut out=BTreeMap::new();
    for (raw,row) in rows{
        let name=raw.to_ascii_lowercase();
        let obj=row.as_object().ok_or("Server MCP non valido")?;
        if obj.keys().any(|k|!matches!(k.as_str(),"type"|"command"|"args"|"cwd"|"url"|"env"|"headers")){return Err(format!("{name}: campo non supportato"));}
        for key in ["env","headers"] {if let Some(v)=obj.get(key){if !v.as_object().is_some_and(|v|v.is_empty()){return Err(format!("{name}: credenziali e variabili personalizzate non supportate"));}}}
        let string=|k:&str|->Result<String,String>{match obj.get(k){None=>Ok(String::new()),Some(v)=>v.as_str().map(str::to_owned).ok_or_else(||format!("{name}: {k} non valido"))}};
        let mut spec=ExternalMcp{command:string("command")?,cwd:string("cwd")?,url:string("url")?,..ExternalMcp::default()};
        if let Some(a)=obj.get("args"){spec.args=serde_json::from_value(a.clone()).map_err(|_|"args deve essere una lista di stringhe")?;}
        let kind=string("type")?;
        if !kind.is_empty() && !((spec.url.is_empty()&&kind=="stdio")||(!spec.url.is_empty()&&matches!(kind.as_str(),"http"|"streamable-http"|"streamable_http"))){return Err("Trasporto MCP non supportato".into());}
        if !spec.command.is_empty(){spec.command=executable(&spec.command)?.to_string_lossy().into_owned();}
        validate(&name,&spec)?;
        if out.insert(name,spec).is_some(){return Err("Nomi MCP duplicati".into());}
    }
    Ok(out)
}
pub fn payload(spec:&ExternalMcp)->Value{
    if !spec.url.is_empty(){json!({"url":spec.url})}else{let mut v=json!({"command":spec.command,"args":spec.args,"env":{}});if !spec.cwd.is_empty(){v["cwd"]=json!(spec.cwd);}if !spec.blender_exe.is_empty(){v["env"]["BLENDER_PATH"]=json!(spec.blender_exe);}v}
}
pub fn enabled(config:&Config)->Vec<(String,Value)>{
    config.external_mcp.iter().filter(|(n,s)|s.enabled&&validate(n,s).is_ok()).map(|(n,s)|(format!("ext-{n}"),payload(s))).collect()
}
pub fn managed_name(n:&str)->bool{matches!(n,"ai-launcher-rea"|"ai-launcher-llm-wiki")||n.strip_prefix(PREFIX).is_some_and(valid_name)}

pub fn check(name: String, server: Value) -> mpsc::Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = Connection::new(server).operation("tools/list", json!({})).and_then(|value| {
            let tools = value["tools"].as_array().ok_or("tools/list non ha restituito strumenti")?;
            Ok(format!("MCP {name}: raggiungibile · {} strumenti nella prima pagina", tools.len()))
        });
        let _ = tx.send(result.map_err(|error| format!("MCP {name}: {error}")));
    });
    rx
}
#[cfg(test)]mod tests{use super::*;
#[test]fn card_registry_groups_only_owned_servers(){
    let mut c=Config::default();
    c.external_mcp.insert("unreal-mcp".into(),unreal());
    c.external_mcp.insert("blender".into(),ExternalMcp::default());
    c.external_mcp.insert("photocraft".into(),ExternalMcp{command:r"C:\Apps\photocraft-cli.exe".into(),args:vec!["mcp".into()],..Default::default()});
    c.external_mcp.insert("custom".into(),unreal());
    assert_eq!(card_servers(&c,"unreal-mcp"),vec!["unreal-mcp".to_owned()]);
    assert_eq!(card_servers(&c,"blender-mcp"),vec!["blender".to_owned()]);
    assert_eq!(card_servers(&c,"artcraft-suite"),vec!["photocraft".to_owned()]);
    assert!(card_servers(&c,"rea").is_empty());
}
#[test]fn local_http_only(){let s=unreal();assert!(validate("unreal",&s).is_ok());for url in ["https://example.com/mcp","http://127.0.0.1:8000/mcp?secret=x","http://127.0.0.1.example.com:8000/mcp"]{assert!(validate("unreal",&ExternalMcp{url:url.into(),..s.clone()}).is_err());}}
#[test]fn enable_and_disable(){let mut c=Config::default();c.external_mcp.insert("unreal".into(),unreal());assert!(enabled(&c).is_empty());c.external_mcp.get_mut("unreal").unwrap().enabled=true;assert_eq!(enabled(&c),vec![("ext-unreal".into(),json!({"url":UNREAL_URL}))]);assert!(managed_name("ai-launcher-ext-unreal"));assert!(!managed_name("personal"));}
}

#[cfg(test)]
mod blender_setup_tests {
    use super::*;
    #[test]
    fn blender_folder_requires_exe_and_preserves_spaces() {
        let folder=std::env::temp_dir().join(format!("Nexus Blender test {}",std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        assert!(blender_in(&folder).is_err());
        let exe=folder.join("blender.exe");fs::write(&exe,b"test").unwrap();
        assert_eq!(blender_in(&folder).unwrap(),exe);
        let spec=ExternalMcp{command:exe.to_string_lossy().into_owned(),blender_exe:exe.to_string_lossy().into_owned(),..Default::default()};
        assert!(validate("blender",&spec).is_ok());
        assert!(validate("other",&spec).is_err());
        assert_eq!(payload(&spec)["env"]["BLENDER_PATH"],json!(spec.blender_exe));
        fs::remove_dir_all(&folder).unwrap();
    }
    #[test]
    fn legacy_external_config_still_loads() {
        let spec:ExternalMcp=serde_json::from_value(json!({"enabled":true,"url":UNREAL_URL})).unwrap();
        assert!(spec.blender_exe.is_empty());
        assert!(validate("unreal-mcp",&spec).is_ok());
    }
}
