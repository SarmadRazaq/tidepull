//! Looks at a URL without downloading it.
use crate::http::{self, Browser, HttpError, Request};
use crate::state::Env;
use crate::worker::{judge, Asked, Verdict};
use crate::{filename, settings};
use dm_api::{Credentials, EngineError, ProbeInfo};
use url::Url;

pub fn probe(
    env: &Env,
    agent: &ureq::Agent,
    url: &Url,
    referer: Option<&str>,
    own: Option<&Credentials>,
    browser: &Browser,
) -> Result<ProbeInfo, EngineError> {
    let saved = |u: &Url| env.saved(u);
    let mut asked = Asked {
        fresh: true,
        range: Some((0, Some(0))),
        ..Asked::default()
    };
    loop {
        let r = http::send(
            agent,
            &Request {
                url,
                referer,
                browser,
                range: asked.range,
                if_range: None,
                own,
                saved: &saved,
            },
        )
        .map_err(|e| match e {
            HttpError::Transient(e) | HttpError::Fatal(e) => e,
            HttpError::ProxyAuth => EngineError::Http { status: 407 },
        })?;
        let (size, resumable) = match judge(&asked, &r.head) {
            Verdict::Begin { size, resumable } => (size, resumable),
            Verdict::WithoutRange => {
                asked.range = None;
                continue;
            }
            Verdict::Auth(_) => return Err(EngineError::AuthRequired),
            Verdict::Status if r.head.status == 401 => return Err(EngineError::AuthRequired),
            Verdict::Status => {
                return Err(EngineError::Http {
                    status: r.head.status,
                })
            }
            Verdict::Encoded => {
                return Err(EngineError::Protocol("unexpected Content-Encoding".into()))
            }
            Verdict::Bad(m) => return Err(EngineError::Protocol(m.into())),
            _ => return Err(EngineError::Protocol("unexpected response".into())),
        };
        let file_name = filename::choose(r.head.disposition.as_deref(), &r.url);
        let (category, suggested_dir) = settings::categorize(&env.settings(), &file_name);
        return Ok(ProbeInfo {
            final_url: r.url.to_string(),
            file_name,
            size,
            resumable,
            category,
            suggested_dir,
        });
    }
}
