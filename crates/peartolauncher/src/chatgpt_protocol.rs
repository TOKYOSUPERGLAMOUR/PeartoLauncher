//! Restricted conversion of the managed clients' chat calls to the documented
//! Sign in with ChatGPT Responses format. No arbitrary upstream requests.
use serde_json::{Value,json};
use std::{io::BufRead,sync::atomic::{AtomicBool,Ordering}};
const TOOL_NS:&str="agent_tools";
fn text(v:&Value)->Result<&str,String>{v.as_str().ok_or("Testo non valido".into())}
fn content(v:&Value,assistant:bool)->Result<Vec<Value>,String>{
    let kind=if assistant{"output_text"}else{"input_text"};
    if let Some(s)=v.as_str(){return Ok(vec![json!({"type":kind,"text":s})]);}
    if v.is_null(){return Ok(vec![]);}
    let mut result=Vec::new();for p in v.as_array().ok_or("Contenuto non supportato")?{match p["type"].as_str(){
        Some("text")=>result.push(json!({"type":kind,"text":text(&p["text"])?})),
        Some("image_url") if !assistant=>{let url=text(&p["image_url"]["url"])?;if !url.starts_with("data:image/") && !url.starts_with("https://"){return Err("Immagine non supportata".into());}result.push(json!({"type":"input_image","image_url":url,"detail":p["image_url"]["detail"].as_str().unwrap_or("auto")}));},
        _=>return Err("Tipo di contenuto non supportato da ChatGPT".into())
    }}Ok(result)
}
fn function_name(v:&Value)->Result<&str,String>{let name=text(v)?;if name.is_empty()||name.len()>128||!name.chars().all(|c|c.is_ascii_alphanumeric()||matches!(c,'_'|'-'|'.')){return Err("Nome funzione non valido".into());}Ok(name)}
pub fn request(v:&Value)->Result<Value,String>{
    if v["n"].as_u64().is_some_and(|n|n!=1){return Err("È supportata una sola risposta".into());}
    let forced_tool = v.get("tool_choice").filter(|choice| choice.is_object())
        .map(|choice| function_name(&choice["function"]["name"])).transpose()?;
    let model=text(&v["model"])?;let mut input=Vec::new();
    for m in v["messages"].as_array().ok_or("messages non valido")?{
        match m["role"].as_str(){
            Some("tool")=>{let output=if let Some(s)=m["content"].as_str(){s.to_owned()}else{m["content"].to_string()};input.push(json!({"type":"function_call_output","call_id":text(&m["tool_call_id"])? ,"output":output}));},
            Some(role @ ("system"|"developer"|"user"|"assistant"))=>{
                let role=if role=="system"{"developer"}else{role};let c=content(&m["content"],role=="assistant")?;
                if !c.is_empty(){
                    if let Some(s)=m["content"].as_str(){input.push(json!({"role":role,"content":s}));}
                    else if role=="assistant"{let combined=c.iter().filter_map(|v|v["text"].as_str()).collect::<Vec<_>>().join("\n");input.push(json!({"role":role,"content":combined}));}
                    else{input.push(json!({"role":role,"content":c}));}
                }
                if role=="assistant"{if let Some(calls)=m["tool_calls"].as_array(){for t in calls{
                    if t["type"]!="function"{return Err("Tipo di tool non supportato".into());}
                    let name = function_name(&t["function"]["name"])?;
                    let mut call = json!({"type":"function_call","call_id":text(&t["id"])?,"name":name,"arguments":text(&t["function"]["arguments"])?});
                    if forced_tool != Some(name) { call["namespace"] = json!(TOOL_NS); }
                    input.push(call);
                }}}
            }, _=>return Err("Ruolo messaggio non supportato".into())
        }
    }
    if input.is_empty(){return Err("Nessun messaggio".into());}
    let mut out=json!({"model":model,"input":input,"stream":true,"store":false});
    if let Some(tools)=v["tools"].as_array(){let mut defs=Vec::new();for tool in tools{
        if tool["type"]!="function"{return Err("Sono supportate solo funzioni locali".into());}
        let f=&tool["function"];let name=function_name(&f["name"])?;let parameters=f.get("parameters").cloned().unwrap_or_else(||json!({"type":"object","properties":{}}));
        defs.push(json!({"type":"function","name":name,"description":f["description"].as_str().unwrap_or(""),"parameters":parameters,"strict":f["strict"].as_bool().unwrap_or(false)}));
    }if !defs.is_empty(){
        let mut upstream_tools = Vec::new();
        if let Some(name) = forced_tool {
            // A named Responses tool choice only accepts type and name. Keep
            // that function at the top level, with other definitions grouped.
            let index = defs.iter().position(|tool| tool["name"] == name)
                .ok_or("Funzione selezionata assente dagli strumenti disponibili")?;
            upstream_tools.push(defs.remove(index));
            out["tool_choice"] = json!({"type":"function","name":name});
        } else if let Some(choice) = v["tool_choice"].as_str().filter(|choice| matches!(*choice,"auto"|"none"|"required")) {
            out["tool_choice"] = json!(choice);
        }
        if !defs.is_empty() {
            upstream_tools.push(json!({"type":"namespace","name":TOOL_NS,"description":"Local functions executed by the selected agent","tools":defs}));
        }
        out["tools"] = json!(upstream_tools);
        if let Some(p)=v["parallel_tool_calls"].as_bool(){out["parallel_tool_calls"]=json!(p);}
    }}
    match v["response_format"]["type"].as_str(){Some("json_object")=>out["text"]=json!({"format":{"type":"json_object"}}),Some("json_schema")=>{let mut format=v["response_format"]["json_schema"].clone();if !format.is_object(){return Err("JSON schema non valido".into());}format["type"]=json!("json_schema");out["text"]=json!({"format":format});},_=>{}}
    if let Some(effort)=v["reasoning_effort"].as_str().filter(|s|matches!(*s,"none"|"minimal"|"low"|"medium"|"high"|"xhigh")){out["reasoning"]=json!({"effort":effort});}
    Ok(out)
}

#[cfg(test)]
#[test]
fn named_function_choice_uses_a_top_level_definition() {
    let converted = request(&json!({
        "model":"gpt",
        "messages":[
            {"role":"user","content":"make a plan"},
            {"role":"assistant","tool_calls":[{"id":"c1","type":"function","function":{"name":"agent_plan","arguments":"{}"}}]},
            {"role":"tool","tool_call_id":"c1","content":"plan saved"}
        ],
        "tools":[{"type":"function","function":{"name":"read"}},{"type":"function","function":{"name":"agent_plan"}}],
        "tool_choice":{"type":"function","function":{"name":"agent_plan"}}
    })).unwrap();
    assert_eq!(converted["tool_choice"], json!({"type":"function","name":"agent_plan"}));
    assert_eq!(converted["tools"][0]["name"], "agent_plan");
    assert_eq!(converted["tools"][1]["tools"][0]["name"], "read");
    assert!(converted["input"][1].get("namespace").is_none());
}
fn from_response(v:&Value,model:&str)->Result<Value,String>{
    let mut body=String::new();let mut calls=Vec::new();let mut refusal=String::new();
    for item in v["output"].as_array().ok_or("Risposta senza output")?{match item["type"].as_str(){
        Some("message")=>{for p in item["content"].as_array().into_iter().flatten(){match p["type"].as_str(){Some("output_text")=>body.push_str(p["text"].as_str().unwrap_or("")),Some("refusal")=>refusal.push_str(p["refusal"].as_str().unwrap_or("")),_=>{}}}},
        Some("function_call")=>{let name=text(&item["name"])?;let name=name.strip_prefix("agent_tools.").unwrap_or(name);calls.push(json!({"id":text(&item["call_id"])? ,"type":"function","function":{"name":name,"arguments":text(&item["arguments"])?}}));},
        Some("reasoning")=>{},_=>return Err("Output Responses non supportato dall'agente".into())
    }}
    let finish=if calls.is_empty(){"stop"}else{"tool_calls"};let mut message=json!({"role":"assistant","content":if body.is_empty()&&!calls.is_empty(){Value::Null}else{json!(body)}});
    if !calls.is_empty(){message["tool_calls"]=json!(calls);}if !refusal.is_empty(){message["refusal"]=json!(refusal);if body.is_empty()&&calls.is_empty(){message["content"]=json!(refusal);}}
    let usage=&v["usage"];let usage=json!({"prompt_tokens":usage["input_tokens"].as_u64().unwrap_or(0),"completion_tokens":usage["output_tokens"].as_u64().unwrap_or(0),"total_tokens":usage["total_tokens"].as_u64().unwrap_or(0)});
    Ok(json!({"id":v["id"],"object":"chat.completion","created":v["created_at"].as_u64().unwrap_or(0),"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish}],"usage":usage}))
}
fn safe_code(v:&Value)->String{v.as_str().filter(|s|s.len()<120&&s.chars().all(|c|c.is_ascii_alphanumeric()||c=='_')).unwrap_or("unknown_error").to_owned()}
// Consume the official stream to its terminal event. Do not return partial
// output as a successful completion if quota or transport fails mid-stream.
pub fn complete(mut reader:impl BufRead,model:&str,stop:&AtomicBool)->Result<Value,String>{
    let mut line=String::new();let mut data=String::new();let mut total=0usize;loop{
        if stop.load(Ordering::Acquire){return Err("Sessione ChatGPT terminata".into());}
        line.clear();let n=reader.read_line(&mut line).map_err(|_|"Stream ChatGPT interrotto")?;if n==0{return Err("Stream terminato senza response.completed".into());}
        total=total.saturating_add(n);if total>64*1024*1024{return Err("Risposta ChatGPT troppo grande".into());}
        let line=line.trim_end_matches(['\r','\n']);if let Some(s)=line.strip_prefix("data:"){if !data.is_empty(){data.push('\n');}data.push_str(s.trim_start());continue;}if !line.is_empty()||data.is_empty(){continue;}
        if data=="[DONE]"{return Err("Stream terminato senza response.completed".into());}
        let e:Value=serde_json::from_str(&data).map_err(|_|"Evento Responses non valido")?;data.clear();match e["type"].as_str(){
            Some("response.completed")=>return from_response(&e["response"],model),
            Some("response.failed")=>return Err(format!("ChatGPT: {}",safe_code(&e["response"]["error"]["code"]))),
            Some("response.incomplete")=>return Err(format!("Risposta incompleta: {}",safe_code(&e["response"]["incomplete_details"]["reason"]))),
            Some("error")=>return Err(format!("ChatGPT: {}",safe_code(&e["code"]))),_=>{}
        }
    }
}
// Some managed clients insist on Chat Completions SSE. The initial adapter
// emits the validated completed result as a sequence of compatible chunks.
pub fn sse(v:&Value)->String{
    let mut out=String::new();let mut push=|delta:Value,finish:Value|{let chunk=json!({"id":v["id"],"object":"chat.completion.chunk","created":v["created"],"model":v["model"],"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});out.push_str(&format!("data: {chunk}\n\n"));};
    let m=&v["choices"][0]["message"];push(json!({"role":"assistant","content":""}),Value::Null);
    if let Some(s)=m["content"].as_str(){if !s.is_empty(){push(json!({"content":s}),Value::Null);}}
    if let Some(s)=m["refusal"].as_str(){push(json!({"refusal":s}),Value::Null);}
    if let Some(calls)=m["tool_calls"].as_array(){for (i,c) in calls.iter().enumerate(){let mut c=c.clone();c["index"]=json!(i);push(json!({"tool_calls":[c]}),Value::Null);}}
    push(json!({}),v["choices"][0]["finish_reason"].clone());out.push_str(&format!("data: {}\n\ndata: [DONE]\n\n",json!({"id":v["id"],"object":"chat.completion.chunk","created":v["created"],"model":v["model"],"choices":[],"usage":v["usage"]})));out
}
#[cfg(test)]mod tests{use super::*;#[test]fn conversion(){let v=request(&json!({"model":"gpt","messages":[{"role":"system","content":"instruction"},{"role":"user","content":"hello"},{"role":"assistant","tool_calls":[{"id":"c1","type":"function","function":{"name":"read","arguments":"{}"}}]},{"role":"tool","tool_call_id":"c1","content":"file"}],"tools":[{"type":"function","function":{"name":"read"}}],"temperature":0.5,"max_tokens":42})).unwrap();assert_eq!(v["input"][0]["role"],"developer");assert_eq!(v["input"][3]["type"],"function_call_output");assert_eq!(v["tools"][0]["type"],"namespace");assert_eq!(v["store"],false);assert!(v.get("max_tokens").is_none()&&v.get("temperature").is_none());}#[test]fn terminal_required(){let stop=AtomicBool::new(false);assert!(complete("data: {\"type\":\"response.output_text.delta\",\"delta\":\"hi\"}\n\n".as_bytes(),"gpt",&stop).is_err());let completed=json!({"type":"response.completed","response":{"id":"r","output":[{"type":"message","content":[{"type":"output_text","text":"hi"}]},{"type":"function_call","name":"read","call_id":"c","arguments":"{}"}]}});let r=complete(format!("data: {completed}\n\n").as_bytes(),"gpt",&stop).unwrap();assert_eq!(r["choices"][0]["finish_reason"],"tool_calls");assert!(sse(&r).contains("[DONE]"));}}
