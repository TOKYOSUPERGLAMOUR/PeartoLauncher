//! Personal/local Sign in with ChatGPT. OAuth tokens stay in the launcher.
//! Only managed applications receive a temporary loopback capability.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, io::{Read, Write, BufReader}, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, AtomicUsize, AtomicU64, Ordering}, mpsc::{self, Receiver}}, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN}};
use reqwest::blocking::Client;

const ISS: &str = "https://auth.openai.com";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const API: &str = "https://api.openai.com/v1";
const SCOPES: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const MAX_BODY: usize = 32 * 1024 * 1024;
const AUTH_FILE: &str = "Config/chatgpt.dpapi";
const HOST_FILE: &str = "Config/chatgpt-host.txt";

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Model { pub slug: String, pub name: String, pub context: u32 }
#[derive(Clone)]
pub struct Connection { pub url: String, pub key: String, pub models: Vec<Model> }
impl Connection {
    pub fn preferred_model(&self, config: &peartolauncher::Config) -> Option<&Model> {
        self.models.iter().find(|m| !config.chatgpt_default.is_empty() && m.slug == config.chatgpt_default)
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Account { client_id: String, subject: String, email: String, id_token: String, access: String, refresh: String, scope: String, expires: u64, models: Vec<Model> }
impl Account {
    fn permitted(&self) -> bool { !self.access.is_empty() && self.scope.split_whitespace().any(|s| s=="chatgpt.tokens.use.direct") }
}
fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() }
fn random(n: usize) -> Result<String,String> { let mut b=vec![0;n]; getrandom::fill(&mut b).map_err(|_|"Generazione casuale non riuscita")?; Ok(URL_SAFE_NO_PAD.encode(b)) }
fn client() -> Result<Client,String> { Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(12)).timeout(Duration::from_secs(300)).build().map_err(|_|"Client HTTPS non disponibile".into()) }
fn checked(root:&Path, rel:&str)->Result<PathBuf,String>{ let path=root.join(rel); crate::skills::checked(root,&path)?; Ok(path) }
pub(crate) fn atomic_write(root:&Path, rel:&str, bytes:&[u8])->Result<(),String>{
    let path=checked(root,rel)?; let tmp=path.with_extension(format!("{}.tmp",random(10)?));
    let result=(|| { let mut f=fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|_|"Scrittura account non riuscita")?; f.write_all(bytes).and_then(|_|f.sync_all()).map_err(|_|"Scrittura account non riuscita")?; drop(f); fs::rename(&tmp,&path).map_err(|_|"Salvataggio account non riuscito".into()) })();
    if result.is_err(){let _=fs::remove_file(&tmp);} result
}
pub(crate) fn crypt(bytes:&[u8], encrypt:bool)->Result<Vec<u8>,String>{
    let mut input=CRYPT_INTEGER_BLOB{cbData:bytes.len().try_into().map_err(|_|"Credenziali troppo grandi")?,pbData:bytes.as_ptr() as *mut u8};
    let mut output=CRYPT_INTEGER_BLOB{cbData:0,pbData:std::ptr::null_mut()};
    let ok=unsafe { if encrypt { CryptProtectData(&mut input,std::ptr::null(),std::ptr::null(),std::ptr::null_mut(),std::ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output) } else { CryptUnprotectData(&mut input,std::ptr::null_mut(),std::ptr::null(),std::ptr::null_mut(),std::ptr::null(),CRYPTPROTECT_UI_FORBIDDEN,&mut output) } };
    if ok==0 || output.pbData.is_null(){return Err("Credenziali non accessibili all'utente Windows corrente".into());}
    let result=unsafe { let v=std::slice::from_raw_parts(output.pbData,output.cbData as usize).to_vec(); std::ptr::write_bytes(output.pbData,0,output.cbData as usize); LocalFree(output.pbData.cast()); v }; Ok(result)
}
fn save(root:&Path,a:&Account)->Result<(),String>{ let bytes=serde_json::to_vec(a).map_err(|_|"Account non valido")?; atomic_write(root,AUTH_FILE,&crypt(&bytes,true)?) }
fn load(root:&Path)->Result<Account,String>{let p=checked(root,AUTH_FILE)?; if !p.exists(){return Ok(Account::default());} let bytes=fs::read(p).map_err(|_|"Account non leggibile")?; serde_json::from_slice(&crypt(&bytes,false)?).map_err(|_|"Account danneggiato".into())}
fn host(root:&Path)->Result<String,String>{
    let path=checked(root,HOST_FILE)?; if path.exists(){let h=fs::read_to_string(path).map_err(|_|"Host ID non leggibile")?; if h.starts_with("urn:uuid:") && h.len()==45 {return Ok(h);} return Err("Host ID non valido".into());}
    let mut b=[0u8;16]; getrandom::fill(&mut b).map_err(|_|"Host ID non disponibile")?; b[6]=(b[6]&15)|64;b[8]=(b[8]&63)|128;
    let x=b.iter().map(|v|format!("{v:02x}")).collect::<String>(); let h=format!("urn:uuid:{}-{}-{}-{}-{}",&x[..8],&x[8..12],&x[12..16],&x[16..20],&x[20..]); atomic_write(root,HOST_FILE,h.as_bytes())?; Ok(h)
}
fn json_response(resp:reqwest::blocking::Response)->Result<Value,String>{ let status=resp.status(); if !status.is_success(){return Err(format!("OpenAI HTTP {}",status.as_u16()));} serde_json::from_reader(resp.take(4*1024*1024)).map_err(|_|"Risposta OpenAI non valida".into()) }
fn form(c:&Client,url:&str,pairs:&[(&str,&str)])->Result<reqwest::blocking::Response,String>{
    let mut serializer=url::form_urlencoded::Serializer::new(String::new()); serializer.extend_pairs(pairs.iter().copied()); let data=serializer.finish();
    c.post(url).header("Content-Type","application/x-www-form-urlencoded").body(data).send().map_err(|_|"Connessione OpenAI non riuscita".into())
}
fn field<'a>(v:&'a Value,k:&str)->Result<&'a str,String>{v[k].as_str().filter(|s|!s.is_empty()).ok_or_else(||format!("Risposta priva di {k}"))}
fn verify_identity(c:&Client,token:&str,client_id:&str,nonce:&str)->Result<Value,String>{
    use jsonwebtoken::{decode,decode_header,Algorithm,DecodingKey,Validation,jwk::JwkSet};
    let header=decode_header(token).map_err(|_|"ID token non valido")?;
    if !matches!(header.alg,Algorithm::RS256|Algorithm::RS384|Algorithm::RS512|Algorithm::PS256|Algorithm::PS384|Algorithm::PS512|Algorithm::ES256|Algorithm::ES384|Algorithm::EdDSA){return Err("Algoritmo ID token non supportato".into());}
    let kid=header.kid.ok_or("ID token senza kid")?;
    let keys=json_response(c.get(format!("{ISS}/.well-known/jwks.json")).send().map_err(|_|"JWKS non disponibile")?)?;
    let keys:JwkSet=serde_json::from_value(keys).map_err(|_|"JWKS non valido")?;
    let key=keys.find(&kid).ok_or("Chiave ID token non trovata")?;
    let dk=DecodingKey::from_jwk(key).map_err(|_|"Chiave ID token non valida")?;
    let mut validation=Validation::new(header.alg); validation.set_issuer(&[ISS]);validation.set_audience(&[client_id]);validation.set_required_spec_claims(&["exp","iss","aud","sub"]); validation.leeway=5;
    let claims=decode::<Value>(token,&dk,&validation).map_err(|_|"Firma o identità OpenAI non valida")?.claims;
    if claims["nonce"].as_str()!=Some(nonce) || claims["iat"].as_u64().is_none_or(|i| i>now()+5) || field(&claims,"sub").is_err(){return Err("Identità OpenAI non valida".into());} Ok(claims)
}
fn replace_tokens(a:&mut Account,v:&Value,initial:bool)->Result<(),String>{
    if !field(v,"token_type")?.eq_ignore_ascii_case("Bearer"){return Err("Tipo di token inatteso".into());}
    let access=field(v,"access_token")?.to_owned(); let expires=v["expires_in"].as_u64().filter(|n|*n>0).ok_or("Scadenza token assente")?;
    let scope=if initial {field(v,"scope")?.to_owned()} else {v["scope"].as_str().unwrap_or(&a.scope).to_owned()};
    let refresh=if initial {v["refresh_token"].as_str().unwrap_or("").to_owned()} else {v["refresh_token"].as_str().unwrap_or(&a.refresh).to_owned()};
    a.access=access;a.expires=now().saturating_add(expires);a.scope=scope;a.refresh=refresh; Ok(())
}
fn refresh(root:&Path,c:&Client,a:&mut Account)->Result<(),String>{
    if !a.permitted(){return Err("Autorizza l'uso del piano ChatGPT nella sezione Account".into());}
    if a.expires>now()+90{return Ok(());} if a.refresh.is_empty(){return Err("Accedi nuovamente a ChatGPT".into());}
    let v=json_response(form(c,TOKEN,&[("grant_type","refresh_token"),("client_id",&a.client_id),("refresh_token",&a.refresh),("resource",API)])?)?;
    replace_tokens(a,&v,false)?; save(root,a)?; if !a.permitted(){return Err("Uso del piano ChatGPT non autorizzato".into());} Ok(())
}
fn list(c:&Client,a:&Account)->Result<Vec<Model>,String>{
    let v=json_response(c.get(format!("{API}/models")).bearer_auth(&a.access).send().map_err(|_|"Catalogo ChatGPT non raggiungibile")?)?;
    let mut models=Vec::new(); for m in v["models"].as_array().ok_or("Catalogo ChatGPT non valido")? { if m["visibility"]!="list"{continue;} let slug=field(m,"slug")?; if slug.len()>128 || !slug.chars().all(|x|x.is_ascii_alphanumeric()||matches!(x,'-'|'_'|'.')){continue;} if models.iter().any(|x:&Model|x.slug==slug){continue;} models.push(Model{slug:slug.into(),name:m["display_name"].as_str().unwrap_or(slug).into(),context:m["context_window"].as_u64().and_then(|x|u32::try_from(x).ok()).unwrap_or(32768).clamp(4096,1_000_000)}); }
    if models.is_empty(){return Err("Nessun modello ChatGPT disponibile per questo account".into());} Ok(models)
}

fn callback(server:&Server,state:&str,old:&str,cancel:&AtomicBool)->Result<(Request,String,String),String>{
    let end=Instant::now()+Duration::from_secs(300); while Instant::now()<end && !cancel.load(Ordering::Acquire) {
        let Some(req)=server.recv_timeout(Duration::from_millis(200)).map_err(|_|"Callback non disponibile")? else{continue;};
        let url=url::Url::parse(&format!("http://127.0.0.1{}",req.url())).ok();
        let Some(url)=url.filter(|u|u.path()=="/auth/callback" && req.method()==&Method::Get) else{let _=req.respond(Response::from_string("Not found").with_status_code(StatusCode(404)));continue;};
        let mut q=HashMap::new(); let mut duplicate=false; for (k,v) in url.query_pairs(){if q.insert(k.into_owned(),v.into_owned()).is_some(){duplicate=true;}}
        if duplicate || q.get("state").map(String::as_str)!=Some(state){let _=req.respond(Response::from_string("Invalid authorization state").with_status_code(StatusCode(400)));continue;}
        if q.contains_key("error"){let _=req.respond(Response::from_string("Authorization cancelled. Return to PeartoLauncher."));return Err("Autorizzazione annullata o negata".into());}
        let id=q.get("client_id").map(String::as_str).unwrap_or(old);
        if !id.starts_with("oaiapp_") || (!old.is_empty() && id!=old) || q.get("code").is_none_or(String::is_empty){let _=req.respond(Response::from_string("Invalid authorization response").with_status_code(StatusCode(400)));return Err("Registrazione OAuth non valida".into());}
        let id=id.to_owned(); return Ok((req,q.remove("code").unwrap(),id));
    } Err("Autorizzazione scaduta o annullata".into())
}
fn sign_in(root:&Path,cancel:&AtomicBool)->Result<Account,String>{
    let c=client()?; let mut a=load(root)?; let host=host(root)?;
    let server=Server::http("127.0.0.1:0").map_err(|_|"Callback locale non disponibile")?;
    let port=server.server_addr().to_ip().ok_or("Callback locale non disponibile")?.port();
    let redirect=format!("http://127.0.0.1:{port}/auth/callback"); let state=random(32)?;let nonce=random(32)?;let verifier=random(48)?;let challenge=URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut authorize=url::Url::parse(&format!("{ISS}/api/accounts/authorize")).unwrap();
    {let mut q=authorize.query_pairs_mut(); q.extend_pairs([("client_id",if a.client_id.is_empty(){"dynamic_agent_client"}else{&a.client_id}), ("ext_agent_host_id",&host),("response_type","code"),("redirect_uri",&redirect),("scope",SCOPES),("resource",API),("state",&state),("nonce",&nonce),("code_challenge_method","S256"),("code_challenge",&challenge)]);
        if a.client_id.is_empty(){q.append_pair("agent_name_hint","PeartoLauncher");} else if !a.id_token.is_empty(){q.append_pair("id_token_hint",&a.id_token);} if !a.client_id.is_empty() && !a.permitted(){q.append_pair("prompt","consent");}}
    if !crate::open_shell(std::ptr::null_mut(),authorize.as_str()){return Err("Impossibile aprire il browser".into());}
    let (req,code,id)=callback(&server,&state,&a.client_id,cancel)?;
    let result=(||{
        if a.client_id.is_empty(){a.client_id=id.clone();save(root,&a)?;}
        let v=json_response(form(&c,TOKEN,&[("grant_type","authorization_code"),("client_id",&id),("code",&code),("code_verifier",&verifier),("redirect_uri",&redirect),("resource",API)])?)?;
        let token=field(&v,"id_token")?;let claims=verify_identity(&c,token,&id,&nonce)?;
        let sub=field(&claims,"sub")?;if !a.subject.is_empty() && a.subject!=sub{return Err("Account diverso dalla registrazione salvata".into());}
        if cancel.load(Ordering::Acquire){return Err("Autorizzazione annullata".into());}
        a.client_id=id;a.subject=sub.into();a.email=claims["email"].as_str().unwrap_or("Account ChatGPT").into();a.id_token=token.into();replace_tokens(&mut a,&v,true)?;a.models.clear();save(root,&a)?;
        if !a.permitted(){return Err("Accesso effettuato, ma uso del piano ChatGPT non autorizzato".into());}
        a.models=list(&c,&a)?;save(root,&a)?;Ok(a)
    })();
    let msg=if result.is_ok(){"Account connected. Return to PeartoLauncher."}else{"Authorization not completed. Return to PeartoLauncher for details."};let _=req.respond(Response::from_string(msg).with_header(Header::from_bytes("Cache-Control","no-store").unwrap())); result
}

pub struct Service { account:Arc<Mutex<Account>>, stop:Arc<AtomicBool>, conn:Connection, email:String, usage:Arc<Mutex<crate::chatgpt_usage::Usage>>, last_usage_repaint:AtomicU64 }
impl Service {
    pub fn connection(&self)->&Connection{&self.conn}
    pub fn shutdown(&self){self.stop.store(true,Ordering::Release);if let Ok(_guard)=self.account.lock(){}}
    pub fn email(&self)->&str{&self.email}
    pub fn usage(&self)->crate::chatgpt_usage::Usage{self.usage.lock().map(|v|v.clone()).unwrap_or_default()}
    pub fn usage_repaint(&self)->bool{let t=now();self.last_usage_repaint.swap(t,Ordering::Relaxed)!=t}
    pub fn restore(root:&Path)->Result<Option<Self>,String>{let a=load(root)?;if !a.permitted() || a.models.is_empty(){return Ok(None);} Self::start(root.to_owned(),a).map(Some)}
    fn start(root:PathBuf,a:Account)->Result<Self,String>{
        let server=Server::http("127.0.0.1:0").map_err(|_|"Adattatore ChatGPT non disponibile")?; let port=server.server_addr().to_ip().ok_or("Adattatore ChatGPT non disponibile")?.port(); let key=random(32)?;let conn=Connection{url:format!("http://127.0.0.1:{port}"),key,models:a.models.clone()};
        let email=a.email.clone();let account=Arc::new(Mutex::new(a)); let stop=Arc::new(AtomicBool::new(false));let usage=Arc::new(Mutex::new(crate::chatgpt_usage::Usage::default()));let ctx=Arc::new(Context{usage:usage.clone(),root:root.clone(),account:account.clone(),stop:stop.clone(),conn:conn.clone(),client:client()?,active:AtomicUsize::new(0)});
        std::thread::Builder::new().name("chatgpt-adapter".into()).spawn(move||{while !ctx.stop.load(Ordering::Acquire){let req=match server.recv_timeout(Duration::from_millis(150)){Ok(Some(r))=>r,Ok(None)=>continue,Err(_)=>break};if ctx.active.fetch_add(1,Ordering::AcqRel)>=4 {ctx.active.fetch_sub(1,Ordering::AcqRel);error(req,503,"ChatGPT occupato");continue;} let ctx=ctx.clone();std::thread::spawn(move||{let _guard=Active(&ctx.active);handle(req,&ctx);});}}).map_err(|_|"Adattatore ChatGPT non disponibile")?;
        Ok(Self{account,stop,conn,email,usage,last_usage_repaint:AtomicU64::new(0)})
    }
    pub fn login(root:PathBuf,cancel:Arc<AtomicBool>,previous:Option<Self>)->Receiver<Result<Self,String>>{let(tx,rx)=mpsc::channel();std::thread::spawn(move||{if let Some(s)=previous{s.shutdown();drop(s);}let result=sign_in(&root,&cancel).and_then(|a|Self::start(root,a));let _=tx.send(result);});rx}
    pub fn logout(root:PathBuf,service:Option<Self>)->Receiver<Result<String,String>>{let(tx,rx)=mpsc::channel();std::thread::spawn(move||{if let Some(s)=service{s.shutdown();drop(s);}let result=logout_inner(&root);let _=tx.send(result);});rx}
}
impl Drop for Service{fn drop(&mut self){self.stop.store(true,Ordering::Release);}}
fn logout_inner(root:&Path)->Result<String,String>{
    let mut a=load(root)?; let revoked=if a.refresh.is_empty(){true}else{ (|| -> Result<bool,String>{let c=client()?;let config=json_response(c.get(format!("{ISS}/.well-known/openid-configuration")).send().map_err(|_|"Discovery non disponibile")?)?;let endpoint=field(&config,"revocation_endpoint")?;let u=url::Url::parse(endpoint).map_err(|_|"Endpoint di revoca non valido")?;if u.scheme()!="https"||u.host_str()!=Some("auth.openai.com")||!u.username().is_empty()||u.password().is_some()||u.port_or_known_default()!=Some(443){return Err("Endpoint di revoca non valido".into());}Ok(form(&c,endpoint,&[("token",&a.refresh),("token_type_hint","refresh_token"),("client_id",&a.client_id)])?.status().is_success())})().unwrap_or(false)};
    a.access.clear();a.refresh.clear();a.id_token.clear();a.scope.clear();a.expires=0;a.models.clear();save(root,&a)?;Ok(if revoked{"ChatGPT disconnesso"}else{"Sessione locale rimossa; revoca remota non confermata. Verifica ChatGPT → Impostazioni."}.into())
}
struct Context {usage:Arc<Mutex<crate::chatgpt_usage::Usage>>,root:PathBuf,account:Arc<Mutex<Account>>,stop:Arc<AtomicBool>,conn:Connection,client:Client,active:AtomicUsize}
struct Active<'a>(&'a AtomicUsize);impl Drop for Active<'_>{fn drop(&mut self){self.0.fetch_sub(1,Ordering::AcqRel);}}
fn reply(req:Request,status:u16,value:Value){let _=req.respond(Response::from_string(value.to_string()).with_status_code(StatusCode(status)).with_header(Header::from_bytes("Content-Type","application/json").unwrap()));}
fn error(req:Request,status:u16,msg:&str){reply(req,status,json!({"error":{"message":msg,"type":"server_error"}}));}
fn constant_eq(a:&str,b:&str)->bool{a.len()==b.len()&&a.bytes().zip(b.bytes()).fold(0u8,|acc,(x,y)|acc|(x^y))==0}
fn handle(mut req:Request,ctx:&Context){
    let auth=req.headers().iter().find(|h|h.field.equiv("Authorization")).map(|h|h.value.as_str()).unwrap_or("");
    if ctx.stop.load(Ordering::Acquire)||!constant_eq(auth,&format!("Bearer {}",ctx.conn.key)){error(req,401,"Autenticazione locale richiesta");return;}
    if req.method()==&Method::Get && matches!(req.url(),"/v1/models"|"/models") {let rows:Vec<_>=ctx.conn.models.iter().map(|m|json!({"id":m.slug,"object":"model","owned_by":"openai","created":0})).collect();reply(req,200,json!({"object":"list","data":rows}));return;}
    if req.method()!=&Method::Post || !matches!(req.url(),"/v1/chat/completions"|"/chat/completions"){error(req,404,"Rotta non supportata");return;}
    let mut bytes=Vec::new();if req.as_reader().take((MAX_BODY+1) as u64).read_to_end(&mut bytes).is_err()||bytes.len()>MAX_BODY{error(req,400,"Richiesta non valida");return;}
    let Ok(body)=serde_json::from_slice::<Value>(&bytes) else{error(req,400,"JSON non valido");return;};let Some(model)=body["model"].as_str().filter(|m|ctx.conn.models.iter().any(|x|x.slug==*m)) else{error(req,400,"Modello ChatGPT non disponibile");return;};
    let upstream=match crate::chatgpt_protocol::request(&body){Ok(v)=>v,Err(e)=>{error(req,400,&e);return;}};
    let token=(||{let mut a=ctx.account.lock().map_err(|_|"Sessione non disponibile".to_owned())?;if ctx.stop.load(Ordering::Acquire){return Err("Sessione terminata".into());}refresh(&ctx.root,&ctx.client,&mut a)?;Ok::<_,String>(a.access.clone())})();let token=match token{Ok(v)=>v,Err(e)=>{error(req,401,&e);return;}};
    if ctx.stop.load(Ordering::Acquire){error(req,401,"Sessione terminata");return;}
    let response=ctx.client.post(format!("{API}/responses")).bearer_auth(token).header("Content-Type","application/json").body(upstream.to_string()).send();let response=match response{Ok(r)=>r,Err(_)=>{error(req,502,"Connessione Responses API non riuscita");return;}};
    if let Ok(mut usage)=ctx.usage.lock(){usage.observe(model,response.status().as_u16(),response.headers());}
    if !response.status().is_success(){let status=response.status().as_u16();let code=serde_json::from_reader::<_,Value>(response.take(64*1024)).ok().and_then(|v|v.pointer("/error/code").and_then(Value::as_str).map(str::to_owned)).filter(|s|s.len()<120 && s.chars().all(|x|x.is_ascii_alphanumeric()||x=='_')).unwrap_or_default();error(req,status,&format!("OpenAI HTTP {status} {code}"));return;}
    let stream=body["stream"].as_bool().unwrap_or(false);let result=crate::chatgpt_protocol::complete(BufReader::new(response),model,&ctx.stop);
    match result {Ok(v)=>{if let Ok(mut usage)=ctx.usage.lock(){usage.complete(v.pointer("/usage/total_tokens").and_then(Value::as_u64).filter(|n|*n>0));}if stream{let data=crate::chatgpt_protocol::sse(&v);let _=req.respond(Response::from_string(data).with_header(Header::from_bytes("Content-Type","text/event-stream").unwrap()).with_header(Header::from_bytes("Cache-Control","no-cache").unwrap()));}else{reply(req,200,v);}},Err(e)=>error(req,502,&e)}
}
