//! In-memory usage observed from the launcher's own direct ChatGPT requests.
//! Standard API rate limits are NOT the ChatGPT subscription's 5h/weekly quotas.
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Limit {
    pub limit: u64,
    pub remaining: u64,
    pub reset_after: Option<Duration>,
}
impl Limit {
    pub fn percent(&self) -> u8 {
        (((self.limit-self.remaining) as u128*100 + self.limit as u128/2) / self.limit as u128) as u8
    }
    pub fn reset_left(&self, elapsed: Duration) -> Option<Duration> {
        self.reset_after.map(|v|v.saturating_sub(elapsed))
    }
    pub fn current(&self, elapsed: Duration) -> bool {
        // Never turn an expired reading into a fabricated 0% reading.
        self.reset_after.map_or(elapsed < Duration::from_secs(60), |v|elapsed < v)
    }
}
// The documented reset headers are durations such as 1s, 6m0s, 1h2m3s.
fn parse_duration(s: &str) -> Option<Duration> {
    let mut rest=s.trim(); let mut total=0.0_f64;
    if rest.is_empty() || rest.len()>64 {return None;}
    while !rest.is_empty() {
        let end=rest.find(|c:char| !c.is_ascii_digit() && c!='.').unwrap_or(rest.len());
        if end==0 || end==rest.len(){return None;}
        let n: f64=rest[..end].parse().ok()?;
        if !n.is_finite() || n<0.0{return None;}
        rest=&rest[end..];
        let (unit,factor)=if rest.starts_with("ms"){(2,0.001)} else {match rest.as_bytes()[0]{b's'=>(1,1.0),b'm'=>(1,60.0),b'h'=>(1,3600.0),b'd'=>(1,86400.0),_=>return None}};
        total+=n*factor; rest=&rest[unit..];
        if !total.is_finite() || total>31.0*86400.0{return None;}
    }
    Some(Duration::from_secs_f64(total))
}
fn limit(headers:&reqwest::header::HeaderMap, kind:&str)->Option<Limit>{
    let read=|part:&str|headers.get(format!("x-ratelimit-{part}-{kind}").as_str()).and_then(|v|v.to_str().ok());
    let limit=read("limit")?.parse::<u64>().ok()?;
    let remaining=read("remaining")?.parse::<u64>().ok()?;
    if limit==0 || remaining>limit{return None;}
    Some(Limit{limit,remaining,reset_after:read("reset").and_then(parse_duration)})
}
#[derive(Clone, Debug)]
pub struct Reading {
    pub at: Instant,
    pub model: String,
    pub requests: Option<Limit>,
    pub tokens: Option<Limit>,
}
#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub completed: u64,
    pub reported_tokens: u64,
    pub limited: bool,
    pub reading: Option<Reading>,
}
impl Usage {
    pub fn observe(&mut self, model:&str, status:u16, headers:&reqwest::header::HeaderMap){
        // Do not reuse readings from another model or a response without limits.
        self.reading=Some(Reading{at:Instant::now(),model:model.into(),requests:limit(headers,"requests"),tokens:limit(headers,"tokens")});
        self.limited=status==429;
    }
    pub fn complete(&mut self, tokens:Option<u64>){
        self.completed=self.completed.saturating_add(1);
        if let Some(tokens)=tokens{self.reported_tokens=self.reported_tokens.saturating_add(tokens);}
    }
}
#[cfg(test)]mod tests{
    use super::*;
    use reqwest::header::{HeaderMap,HeaderValue};
    #[test]fn reads_only_real_headers(){
        let mut u=Usage::default();let mut h=HeaderMap::new();
        u.observe("gpt",200,&h);assert!(u.reading.as_ref().unwrap().requests.is_none());
        h.insert("x-ratelimit-limit-requests",HeaderValue::from_static("100"));
        h.insert("x-ratelimit-remaining-requests",HeaderValue::from_static("75"));
        h.insert("x-ratelimit-reset-requests",HeaderValue::from_static("1m2.5s"));
        u.observe("gpt",200,&h);let r=u.reading.as_ref().unwrap().requests.as_ref().unwrap();
        assert_eq!(r.percent(),25);assert_eq!(r.reset_left(Duration::from_secs(2)),Some(Duration::from_millis(60500)));
        assert!(!r.current(Duration::from_secs(63)));
        u.observe("another",429,&HeaderMap::new());assert!(u.limited);assert!(u.reading.as_ref().unwrap().requests.is_none());
        u.complete(Some(42));u.complete(None);assert_eq!((u.completed,u.reported_tokens),(2,42));
    }
    #[test]fn invalid_limits_and_durations(){
        let mut h=HeaderMap::new();h.insert("x-ratelimit-limit-tokens",HeaderValue::from_static("10"));h.insert("x-ratelimit-remaining-tokens",HeaderValue::from_static("11"));assert!(limit(&h,"tokens").is_none());
        for s in ["","NaN","1","-1s","1e3s","100d","2x"]{assert!(parse_duration(s).is_none());}
        assert_eq!(parse_duration("1h2m3s"),Some(Duration::from_secs(3723)));
        assert_eq!(parse_duration("250ms"),Some(Duration::from_millis(250)));
    }
}
