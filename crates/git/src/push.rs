//! Pure-Rust Git Smart HTTP v1 `git-receive-pack` push client
//! (`gitprotocol-http(5)` and `gitprotocol-pack(5)`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::str;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gix::hash::Kind as HashKind;
use reqwest::StatusCode;
use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue, USER_AGENT};

use crate::remote::github_git_user;

pub(crate) mod pack;

/// How long each Smart HTTP push request may run before failing.
const PUSH_TIMEOUT: Duration = Duration::from_mins(5);

/// Force-pushes `new_oid` to `refs/heads/{branch}` on `url` over Git Smart HTTP
/// v1 (`git-receive-pack`), authenticating with HTTP Basic
/// `x-access-token:<token>` and never leaking `token` in errors.
pub(crate) fn push_branch(
    repo: &gix::Repository,
    url: &str,
    branch: &str,
    new_oid: gix::ObjectId,
    token: &str,
) -> Result<()> {
    let base = url.trim_end_matches('/');
    let auth = basic_auth_header(token)?;
    let client = Client::builder()
        .timeout(PUSH_TIMEOUT)
        .build()
        .context("build HTTP client for git push")?;

    let advertisement = discover_refs(&client, base, &auth, token)?;
    let ref_name = format!("refs/heads/{branch}");
    let null_oid = gix::ObjectId::null(HashKind::Sha1);
    let old_oid = advertisement
        .refs
        .get(&ref_name)
        .copied()
        .unwrap_or(null_oid);
    if old_oid == new_oid {
        return Ok(());
    }

    let objects = pack::collect_push_objects(repo, new_oid, &advertisement.have_oids)?;
    let pack_bytes = pack::encode_pack_v2(&objects)?;

    let caps = ReceiveCaps {
        report_status: advertisement.capabilities.contains("report-status"),
        sideband: if advertisement.capabilities.contains("side-band-64k") {
            Sideband::Enabled
        } else {
            Sideband::Disabled
        },
    };
    let body = build_receive_pack_body(old_oid, new_oid, &ref_name, caps, &pack_bytes)?;

    let receive_url = format!("{base}/git-receive-pack");
    let response = client
        .post(&receive_url)
        .header(AUTHORIZATION, auth)
        .header(USER_AGENT, user_agent())
        .header(CONTENT_TYPE, "application/x-git-receive-pack-request")
        .header(ACCEPT, "application/x-git-receive-pack-result")
        .body(body)
        .send()
        .map_err(reqwest::Error::without_url)
        .context("git push: POST git-receive-pack")?;

    let status = response.status();
    let bytes = response
        .bytes()
        .map_err(reqwest::Error::without_url)
        .context("git push: read git-receive-pack response")?;
    if status != StatusCode::OK {
        bail!(
            "git push rejected by server (HTTP {}): {}",
            status.as_u16(),
            sanitize_error_body(&bytes, token)
        );
    }

    if caps.report_status {
        parse_receive_status(&bytes, &ref_name, caps.sideband, token)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sideband {
    Enabled,
    Disabled,
}

#[derive(Debug, Clone, Copy)]
struct ReceiveCaps {
    report_status: bool,
    sideband: Sideband,
}

#[derive(Debug)]
pub(crate) struct RefAdvertisement {
    pub(crate) refs: BTreeMap<String, gix::ObjectId>,
    pub(crate) have_oids: BTreeSet<gix::ObjectId>,
    pub(crate) capabilities: BTreeSet<String>,
}

fn discover_refs(
    client: &Client,
    base: &str,
    auth: &HeaderValue,
    token: &str,
) -> Result<RefAdvertisement> {
    let info_url = format!("{base}/info/refs?service=git-receive-pack");
    let response = client
        .get(&info_url)
        .header(AUTHORIZATION, auth.clone())
        .header(USER_AGENT, user_agent())
        .send()
        .map_err(reqwest::Error::without_url)
        .context("git push: GET info/refs?service=git-receive-pack")?;

    let status = response.status();
    let bytes = response
        .bytes()
        .map_err(reqwest::Error::without_url)
        .context("git push: read info/refs response")?;
    if status != StatusCode::OK {
        bail!(
            "git push ref discovery failed (HTTP {}): {}",
            status.as_u16(),
            sanitize_error_body(&bytes, token)
        );
    }
    parse_ref_advertisement(&bytes)
}

pub(crate) fn parse_ref_advertisement(body: &[u8]) -> Result<RefAdvertisement> {
    let packets = parse_pkt_lines(body).context("decode git-receive-pack ref advertisement")?;
    let mut iter = packets.into_iter().peekable();

    match iter.next() {
        Some(PktLine::Payload(line))
            if line.strip_suffix(b"\n").unwrap_or(&line) == b"# service=git-receive-pack" => {}
        other => bail!("unexpected git-receive-pack header: {other:?}"),
    }
    if matches!(iter.peek(), Some(PktLine::Flush)) {
        let _ = iter.next();
    }

    let mut refs = BTreeMap::new();
    let mut have_oids = BTreeSet::new();
    let mut capabilities = BTreeSet::new();
    let mut first_ref_line = true;

    for packet in iter {
        let PktLine::Payload(raw) = packet else {
            break;
        };
        let line = raw.strip_suffix(b"\n").unwrap_or(&raw);
        let (head, caps_bytes) = if first_ref_line {
            first_ref_line = false;
            match line.iter().position(|&byte| byte == 0) {
                Some(nul) => (&line[..nul], Some(&line[nul + 1..])),
                None => (line, None),
            }
        } else {
            (line, None)
        };
        if let Some(caps_raw) = caps_bytes {
            let caps_str = String::from_utf8_lossy(caps_raw);
            for cap in caps_str.split_whitespace() {
                capabilities.insert(cap.to_owned());
            }
        }
        let head_str = String::from_utf8_lossy(head);
        let Some((hex_oid, ref_name)) = head_str.split_once(' ') else {
            continue;
        };
        if ref_name == "capabilities^{}" {
            continue;
        }
        let oid = gix::ObjectId::from_hex(hex_oid.as_bytes())
            .with_context(|| format!("invalid remote oid {hex_oid:?} for {ref_name}"))?;
        if !oid.is_null() {
            have_oids.insert(oid);
        }
        if ref_name != ".have" {
            refs.insert(ref_name.to_owned(), oid);
        }
    }

    Ok(RefAdvertisement {
        refs,
        have_oids,
        capabilities,
    })
}

fn build_receive_pack_body(
    old_oid: gix::ObjectId,
    new_oid: gix::ObjectId,
    ref_name: &str,
    receive_caps: ReceiveCaps,
    pack_bytes: &[u8],
) -> Result<Vec<u8>> {
    let mut caps = Vec::new();
    if receive_caps.report_status {
        caps.push("report-status".to_owned());
    }
    if receive_caps.sideband == Sideband::Enabled {
        caps.push("side-band-64k".to_owned());
    }
    caps.push(format!("agent=verctl/{}", env!("CARGO_PKG_VERSION")));
    let command = format!("{old_oid} {new_oid} {ref_name}\0{}\n", caps.join(" "));
    let mut body = Vec::with_capacity(command.len() + 8 + pack_bytes.len());
    encode_pkt_line(command.as_bytes(), &mut body)?;
    body.extend_from_slice(b"0000");
    body.extend_from_slice(pack_bytes);
    Ok(body)
}

pub(crate) fn parse_receive_status(
    body: &[u8],
    ref_name: &str,
    sideband: Sideband,
    token: &str,
) -> Result<()> {
    let packets = parse_pkt_lines(body).context("decode git-receive-pack status")?;
    let mut status_stream = Vec::new();
    let mut remote_messages = Vec::new();

    if sideband == Sideband::Enabled {
        for packet in packets {
            let PktLine::Payload(frame) = packet else {
                continue;
            };
            let Some((&channel, payload)) = frame.split_first() else {
                continue;
            };
            match channel {
                1 => status_stream.extend_from_slice(payload),
                2 => {
                    let msg = sanitize_error_body(payload, token);
                    if !msg.is_empty() {
                        remote_messages.push(msg);
                    }
                }
                3 => {
                    let err = sanitize_error_body(payload, token);
                    bail!("git push remote error: {err}");
                }
                other => bail!("git push received unknown side-band channel {other}"),
            }
        }
    } else {
        status_stream.extend_from_slice(body);
    }

    let inner = parse_pkt_lines(&status_stream).context("decode report-status pkt-lines")?;
    let mut unpack_ok = false;
    let mut ref_ok = false;

    for packet in inner {
        let PktLine::Payload(raw) = packet else {
            continue;
        };
        let line = String::from_utf8_lossy(raw.strip_suffix(b"\n").unwrap_or(&raw)).into_owned();
        if line == "unpack ok" {
            unpack_ok = true;
        } else if let Some(reason) = line.strip_prefix("unpack ") {
            let extra = format_remote_messages(&remote_messages);
            bail!("git push unpack failed: {reason}{extra}");
        } else if let Some(ok_ref) = line.strip_prefix("ok ") {
            if ok_ref == ref_name {
                ref_ok = true;
            }
        } else if let Some(ng) = line.strip_prefix("ng ") {
            let extra = format_remote_messages(&remote_messages);
            bail!("git push rejected {ng}{extra}");
        }
    }

    ensure!(
        unpack_ok,
        "git push did not report `unpack ok`{}",
        format_remote_messages(&remote_messages)
    );
    ensure!(
        ref_ok,
        "git push did not confirm update of {ref_name}{}",
        format_remote_messages(&remote_messages)
    );
    Ok(())
}

fn format_remote_messages(messages: &[String]) -> String {
    if messages.is_empty() {
        String::new()
    } else {
        format!(" (remote: {})", messages.join(" | "))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PktLine {
    Flush,
    Delim,
    ResponseEnd,
    Payload(Vec<u8>),
}

pub(crate) fn encode_pkt_line(payload: &[u8], out: &mut Vec<u8>) -> Result<()> {
    let total = payload
        .len()
        .checked_add(4)
        .context("pkt-line length overflow")?;
    ensure!(total <= 65520, "pkt-line payload exceeds 65516 bytes");
    write!(out, "{total:04x}").context("write pkt-line header")?;
    out.extend_from_slice(payload);
    Ok(())
}

pub(crate) fn parse_pkt_lines(mut input: &[u8]) -> Result<Vec<PktLine>> {
    let mut packets = Vec::new();
    while !input.is_empty() {
        ensure!(input.len() >= 4, "truncated pkt-line length header");
        let len_hex = str::from_utf8(&input[..4]).context("pkt-line header is not UTF-8")?;
        let len = usize::from_str_radix(len_hex, 16)
            .with_context(|| format!("invalid pkt-line hex length {len_hex:?}"))?;
        match len {
            0 => {
                packets.push(PktLine::Flush);
                input = &input[4..];
            }
            1 => {
                packets.push(PktLine::Delim);
                input = &input[4..];
            }
            2 => {
                packets.push(PktLine::ResponseEnd);
                input = &input[4..];
            }
            3 => bail!("invalid pkt-line length 0003"),
            n => {
                ensure!(
                    input.len() >= n,
                    "truncated pkt-line payload: expected {n} bytes, got {}",
                    input.len()
                );
                packets.push(PktLine::Payload(input[4..n].to_vec()));
                input = &input[n..];
            }
        }
    }
    Ok(packets)
}

fn basic_auth_header(token: &str) -> Result<HeaderValue> {
    let encoded = STANDARD.encode(format!("{}:{token}", github_git_user()));
    let mut header = HeaderValue::from_str(&format!("Basic {encoded}"))
        .context("build Basic Authorization header")?;
    header.set_sensitive(true);
    Ok(header)
}

fn user_agent() -> String {
    format!("verctl/{}", env!("CARGO_PKG_VERSION"))
}

fn sanitize_error_body(bytes: &[u8], token: &str) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let trimmed = raw.trim();
    if token.is_empty() {
        trimmed.to_owned()
    } else {
        trimmed.replace(token, "<redacted>")
    }
}

#[cfg(test)]
mod tests;
