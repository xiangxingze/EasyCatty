use super::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedHost {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity_file: String,
    pub pin: Option<String>,
    pub selected: bool,
    pub already_saved: bool,
}

/// Parse quick SSH strings from the omnibar:
/// - `ssh user@host -p 2222` / `ssh -p 2222 user@host` / `ssh -l user host`
/// - `user@host` / `user@host:2222` / `user@[::1]:2222`
pub fn parse_quick_ssh(raw: &str) -> Option<QuickTarget> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let explicit_ssh = tokens
        .first()
        .is_some_and(|t| t.eq_ignore_ascii_case("ssh"));
    if !explicit_ssh && (tokens.len() != 1 || !trimmed.contains('@')) {
        return None;
    }
    let mut port: u16 = 22;
    let mut user = String::new();
    let mut target: Option<&str> = None;
    let mut i = usize::from(explicit_ssh);
    while i < tokens.len() {
        let tok = tokens[i];
        if tok == "-p" {
            let next = tokens.get(i + 1)?;
            port = next.parse::<u16>().ok().filter(|&p| p > 0)?;
            i += 2;
        } else if let Some(rest) = tok.strip_prefix("-p") {
            port = rest.parse::<u16>().ok().filter(|&p| p > 0)?;
            i += 1;
        } else if tok == "-l" {
            user = (*tokens.get(i + 1)?).to_owned();
            i += 2;
        } else if tok.starts_with('-') {
            // Skip unknown flags cleanly (if followed by value for common flags like -i/-o/-J).
            i += if matches!(tok, "-i" | "-o" | "-J" | "-F" | "-b" | "-c") {
                2
            } else {
                1
            };
        } else if target.is_none() {
            target = Some(tok);
            i += 1;
        } else {
            break;
        }
    }
    let mut spec = target?;
    if let Some((u, rest)) = spec.rsplit_once('@') {
        if !u.is_empty() && user.is_empty() {
            user = u.to_owned();
        }
        spec = rest;
    }
    let (host, inline_port) = split_host_port(spec)?;
    if let Some(p) = inline_port {
        port = p;
    }
    if host.is_empty()
        || host.len() > 255
        || host.contains(['@', '/', '\\'])
        || host.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    Some(QuickTarget { host, port, user })
}

fn split_host_port(spec: &str) -> Option<(String, Option<u16>)> {
    if let Some(rest) = spec.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().ok().filter(|&n| n > 0)?),
            None if tail.is_empty() => None,
            None => return None,
        };
        return Some((host.to_owned(), port));
    }
    if let Some((host, p)) = spec.rsplit_once(':')
        && !host.contains(':')
        && let Ok(num) = p.parse::<u16>()
        && num > 0
    {
        return Some((host.to_owned(), Some(num)));
    }
    Some((spec.to_owned(), None))
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> String {
    let trimmed = raw.trim().trim_matches('"');
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(h) = home
    {
        return h.join(rest).to_string_lossy().into_owned();
    }
    trimmed.to_owned()
}

pub fn parse_known_hosts_text(text: &str) -> HashMap<(String, u16), String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('@') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hosts_field), Some(_key_type), Some(key_b64)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if hosts_field.starts_with("|1|") {
            continue;
        }
        let Some(blob) = b64_decode(key_b64) else {
            continue;
        };
        let pin = format!("SHA256:{}", b64_encode_nopad(&sha256(&blob)));
        for token in hosts_field.split(',') {
            if token.is_empty() || token.starts_with('!') || token.contains(['*', '?']) {
                continue;
            }
            if let Some((host, port)) = split_host_port(token) {
                map.entry((host.to_lowercase(), port.unwrap_or(22)))
                    .or_insert_with(|| pin.clone());
            }
        }
    }
    map
}

pub fn parse_ssh_config_text(
    config: &str,
    known: &HashMap<(String, u16), String>,
    home: Option<&Path>,
) -> Vec<ImportedHost> {
    let mut entries: Vec<ImportedHost> = Vec::new();
    let mut active_indices: Vec<usize> = Vec::new();
    for raw_line in config.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.trim(), v.trim().trim_start_matches('=').trim()),
            None => continue,
        };
        if value.is_empty() {
            continue;
        }
        if key.eq_ignore_ascii_case("Host") {
            active_indices.clear();
            for alias in value.split_whitespace() {
                if alias.contains(['*', '?']) || alias.starts_with('!') {
                    continue;
                }
                let idx = entries.len();
                entries.push(ImportedHost {
                    name: alias.to_owned(),
                    host: alias.to_owned(),
                    port: 22,
                    user: String::new(),
                    identity_file: String::new(),
                    pin: None,
                    selected: false,
                    already_saved: false,
                });
                active_indices.push(idx);
            }
            continue;
        }
        for &idx in &active_indices {
            let item = &mut entries[idx];
            if key.eq_ignore_ascii_case("HostName") {
                item.host = value.trim_matches('"').to_owned();
            } else if key.eq_ignore_ascii_case("Port") {
                if let Ok(p) = value.parse::<u16>()
                    && p > 0
                {
                    item.port = p;
                }
            } else if key.eq_ignore_ascii_case("User") {
                item.user = value.trim_matches('"').to_owned();
            } else if key.eq_ignore_ascii_case("IdentityFile") && item.identity_file.is_empty() {
                item.identity_file = expand_tilde(value, home);
            }
        }
    }
    for item in &mut entries {
        if let Some(pin) = known.get(&(item.host.to_lowercase(), item.port)) {
            item.pin = Some(pin.clone());
            item.selected = !item.user.is_empty();
        }
    }
    entries
}

pub fn scan_local_ssh(existing: &[library::Host]) -> (Option<String>, Vec<ImportedHost>) {
    let Some(home) = home_dir() else {
        return (None, Vec::new());
    };
    let ssh_dir = home.join(".ssh");
    let config_path = ssh_dir.join("config");
    let Ok(config_text) = std::fs::read_to_string(&config_path) else {
        return (Some(config_path.to_string_lossy().into_owned()), Vec::new());
    };
    let known_text = std::fs::read_to_string(ssh_dir.join("known_hosts")).unwrap_or_default();
    let known = parse_known_hosts_text(&known_text);
    let mut list = parse_ssh_config_text(&config_text, &known, Some(&home));
    for item in &mut list {
        let exists = existing.iter().any(|h| {
            h.target.host.eq_ignore_ascii_case(&item.host)
                && h.target.port == item.port
                && h.target.user == item.user
        });
        item.already_saved = exists;
        if exists {
            item.selected = false;
        }
    }
    (Some(config_path.to_string_lossy().into_owned()), list)
}

impl EasyCatty {
    pub(crate) fn open_ssh_import(&mut self, cx: &mut Context<Self>) {
        self.queue_visible = false;
        self.drawer = None;
        self.error = self.book.refresh().err();
        let (source, entries) = scan_local_ssh(self.book.hosts_slice());
        self.book.import_source = source;
        self.book.import_entries = entries;
        self.book.import_notice = None;
        self.page = Page::ImportSsh;
        cx.notify();
    }

    pub(crate) fn fill_from_import(&mut self, idx: usize, w: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = self.book.import_entries.get(idx).cloned() else {
            return;
        };
        self.select_host(0, w, cx);
        self.book
            .name
            .update(cx, |s, cx| s.set_value(item.name, w, cx));
        self.host.update(cx, |s, cx| s.set_value(item.host, w, cx));
        self.port
            .update(cx, |s, cx| s.set_value(item.port.to_string(), w, cx));
        self.user.update(cx, |s, cx| s.set_value(item.user, w, cx));
        if let Some(pin) = item.pin {
            self.pin.update(cx, |s, cx| s.set_value(pin, w, cx));
        }
        self.page = Page::Form;
        self.drawer = Some(Drawer::EditHost);
        cx.notify();
    }

    pub(crate) fn commit_ssh_import(&mut self, cx: &mut Context<Self>) {
        let selected: Vec<ImportedHost> = self
            .book
            .import_entries
            .iter()
            .filter(|e| e.selected && !e.already_saved && e.pin.is_some() && !e.user.is_empty())
            .cloned()
            .collect();
        if selected.is_empty() {
            self.error = Some("请先勾选带有可信指纹和用户名的主机。");
            cx.notify();
            return;
        }
        let mut imported = 0usize;
        let mut failed = 0usize;
        for item in selected {
            let Some(pin) = item.pin else { continue };
            let host = library::Host {
                id: 0,
                name: item.name,
                target: Target {
                    host: item.host,
                    port: item.port,
                    user: item.user,
                    pin,
                },
                group: "SSH 导入".into(),
                tags: String::new(),
                favorite: false,
                recent: 0,
                identity: None,
                remembered: false,
                jump_host: None,
            };
            match self.book.library().and_then(|db| db.save(&host, false)) {
                Ok(_) => imported += 1,
                Err(_) => failed += 1,
            }
        }
        self.error = self.book.refresh().err();
        let (source, entries) = scan_local_ssh(self.book.hosts_slice());
        self.book.import_source = source;
        self.book.import_entries = entries;
        self.book.import_notice = Some(if failed == 0 {
            format!("已导入 {imported} 台主机到「SSH 导入」分组。")
        } else {
            format!("已导入 {imported} 台主机，另有 {failed} 台因指纹冲突或格式问题跳过。")
        });
        cx.notify();
    }

    pub(crate) fn ssh_import_panel(&self, cx: &mut Context<Self>) -> Div {
        let entries = &self.book.import_entries;
        let ready = entries
            .iter()
            .filter(|e| !e.already_saved && e.pin.is_some() && !e.user.is_empty())
            .count();
        let chosen = entries
            .iter()
            .filter(|e| e.selected && !e.already_saved && e.pin.is_some() && !e.user.is_empty())
            .count();
        let source = self
            .book
            .import_source
            .as_deref()
            .unwrap_or("~/.ssh/config");

        let mut list = div().flex().flex_col().gap_2();
        if entries.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .rounded_xl()
                    .bg(rgb(theme::p().surface))
                    .border_1()
                    .border_color(rgb(theme::p().border_subtle))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::p().text))
                            .child("未发现可导入的 SSH 主机配置"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme::p().text_muted))
                            .child(format!(
                                "已只读扫描 {source}，仅解析明确 Host 项，跳过通配符并绝不联网抓取指纹。"
                            )),
                    ),
            );
        } else {
            for (idx, item) in entries.iter().enumerate() {
                let can_batch = !item.already_saved && item.pin.is_some() && !item.user.is_empty();
                let user_label = if item.user.is_empty() {
                    "<未指定用户>"
                } else {
                    item.user.as_str()
                };
                list = list.child(
                    div()
                        .id(("ssh-import-row", idx))
                        .p_3()
                        .rounded_xl()
                        .bg(rgb(if item.selected && can_batch {
                            theme::p().selected
                        } else {
                            theme::p().surface
                        }))
                        .border_1()
                        .border_color(rgb(if item.selected && can_batch {
                            theme::p().accent
                        } else {
                            theme::p().border_subtle
                        }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(theme::p().text))
                                                .child(item.name.clone()),
                                        )
                                        .when(item.already_saved, |r| {
                                            r.child(theme::pill(
                                                "已在主机库",
                                                theme::p().text_muted,
                                                theme::p().accent_bg,
                                            ))
                                        })
                                        .when(!item.already_saved && item.pin.is_some(), |r| {
                                            r.child(theme::pill(
                                                "已匹配 known_hosts 指纹",
                                                theme::p().success_text,
                                                theme::p().success_bg,
                                            ))
                                        })
                                        .when(!item.already_saved && item.pin.is_none(), |r| {
                                            r.child(theme::pill(
                                                "需核对指纹",
                                                theme::p().warn,
                                                theme::p().warn_bg,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(crate::theme::MONO)
                                        .text_xs()
                                        .text_color(rgb(theme::p().text_muted))
                                        .truncate()
                                        .child(format!("{user_label}@{}:{}", item.host, item.port)),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .flex_shrink_0()
                                .when(can_batch, |row| {
                                    row.child(
                                        Button::new(("toggle-import", idx))
                                            .xsmall()
                                            .label(if item.selected { "已选" } else { "选择" })
                                            .on_click(cx.listener(move |ui, _, _, cx| {
                                                if let Some(entry) =
                                                    ui.book.import_entries.get_mut(idx)
                                                {
                                                    entry.selected = !entry.selected;
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                })
                                .when(!item.already_saved, |row| {
                                    row.child(
                                        Button::new(("fill-import", idx))
                                            .xsmall()
                                            .ghost()
                                            .label("填到表单")
                                            .on_click(cx.listener(move |ui, _, w, cx| {
                                                ui.fill_from_import(idx, w, cx);
                                            })),
                                    )
                                }),
                        ),
                );
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                theme::section_card()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::p().text))
                                            .child("本地 OpenSSH 配置只读预览"),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .font_family(crate::theme::MONO)
                                            .text_xs()
                                            .text_color(rgb(theme::p().text_muted))
                                            .child(format!(
                                                "来源：{source} · 发现 {} 台 · 可批量导入 {ready} 台",
                                                entries.len()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .flex_shrink_0()
                                    .child(
                                        Button::new("rescan-ssh")
                                            .small()
                                            .label("重新扫描")
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.open_ssh_import(cx);
                                            })),
                                    )
                                    .child(
                                        Button::new("commit-ssh-import")
                                            .small()
                                            .primary()
                                            .label(format!("导入已选 ({chosen})"))
                                            .on_click(cx.listener(|ui, _, _, cx| {
                                                ui.commit_ssh_import(cx);
                                            })),
                                    ),
                            ),
                    )
                    .when_some(self.book.import_notice.as_ref(), |card, notice| {
                        card.child(theme::pill(
                            notice.clone(),
                            theme::p().success_text,
                            theme::p().success_bg,
                        ))
                    }),
            )
            .child(list)
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut buf = data.to_vec();
    buf.push(0x80);
    while (buf.len() % 64) != 56 {
        buf.push(0);
    }
    buf.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in buf.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn b64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        if b == b'=' {
            break;
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn b64_encode_nopad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        QuickTarget, b64_encode_nopad, parse_known_hosts_text, parse_quick_ssh,
        parse_ssh_config_text, sha256,
    };

    #[test]
    fn parses_quick_ssh_commands() {
        assert_eq!(
            parse_quick_ssh("ssh ops@192.0.2.10 -p 2222"),
            Some(QuickTarget {
                host: "192.0.2.10".into(),
                port: 2222,
                user: "ops".into(),
            })
        );
        assert_eq!(
            parse_quick_ssh("ssh -p2200 -l deploy app.invalid"),
            Some(QuickTarget {
                host: "app.invalid".into(),
                port: 2200,
                user: "deploy".into(),
            })
        );
        assert_eq!(
            parse_quick_ssh("admin@[2001:db8::1]:2222"),
            Some(QuickTarget {
                host: "2001:db8::1".into(),
                port: 2222,
                user: "admin".into(),
            })
        );
        assert_eq!(parse_quick_ssh("production"), None);
    }

    #[test]
    fn parses_ssh_config_and_matches_known_hosts_fingerprint() {
        // Known SHA-256 of b"abc" is ba7816bf... -> base64(no-pad) = ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0
        let digest = b64_encode_nopad(&sha256(b"abc"));
        assert_eq!(digest, "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0");

        let known = parse_known_hosts_text(
            "# comment\n\
             [192.0.2.20]:2222 ssh-ed25519 YWJj\n\
             |1|hashed|entry ssh-ed25519 YWJj\n",
        );
        let config = "\
            Host *\n  ServerAliveInterval 30\n\
            Host edge-demo\n  HostName 192.0.2.20\n  Port 2222\n  User deploy\n\
            Host bare-demo\n  HostName node.invalid\n  User ops\n";
        let hosts = parse_ssh_config_text(config, &known, None);
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts[0].name, "edge-demo");
        assert_eq!(
            hosts[0].pin.as_deref(),
            Some("SHA256:ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0")
        );
        assert!(hosts[0].selected);
        assert_eq!(hosts[1].name, "bare-demo");
        assert!(hosts[1].pin.is_none());
        assert!(!hosts[1].selected);
    }
}
