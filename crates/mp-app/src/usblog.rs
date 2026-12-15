//! Reads `usb_log.txt` from the logging ftd2xx.dll (tools/ftd2xx-shim) put
//! next to MyPlasmCNC.exe, and writes what the program said to the
//! controller in plain words.
//!
//! Log lines: `<µs> W <hex>` (frame sent), `<µs> R <hex>` (bytes read),
//! `<µs> # <text>` (other driver calls).

use std::fmt::Write;

/// One request / reply pair.
#[derive(Debug, Clone)]
pub struct Txn {
    pub t_us: i64,
    pub cmd: u8,
    pub seq: u8,
    pub p: [i32; 5],
    /// Reply values, status byte, event byte.
    pub s: Option<([i32; 5], u8, u8)>,
    /// Same sequence number as the one before: a retry.
    pub retry: bool,
}

pub fn cmd_name(c: u8) -> &'static str {
    match c {
        0x0A => "dwell (queued)",
        0x01 => "move XY (queued)",
        0x02 => "move Z (queued)",
        0x03 => "torch on (queued)",
        0x04 => "set speed (queued)",
        0x05 => "torch off (queued)",
        0x06 => "set position (queued)",
        0x07 => "set accel (queued)",
        0x09 => "Z from touch (queued)",
        0x0B => "wait arc OK (queued)",
        0x0C => "touch-off probe (queued)",
        0x0D => "0x0D (queued)",
        0x0E | 0x0F | 0x10 | 0x15 | 0x16 | 0x17 => "switch search (homing)",
        0x11 => "OUT1 on (queued)",
        0x12 => "OUT1 off (queued)",
        0x13 => "OUT2 on (queued)",
        0x14 => "OUT2 off (queued)",
        0x18 => "wait for input (queued)",
        0x1E => "move XYZA (queued)",
        0x1F => "move Y+A (queued)",
        0x64 => "sync marker (queued)",
        0xC8 => "controlled stop",
        0xC9 => "poll",
        0xCA => "THC parameters",
        0xCB => "resume (clear stop, run)",
        0xCC => "clear stop",
        0xCD => "load parameter set",
        0xCE => "speed index offset",
        0xCF => "plasma start ON",
        0xD0 => "plasma start OFF",
        0xD1 => "0xD1",
        0xD2 => "OUT1 on now",
        0xD3 => "OUT1 off now",
        0xD4 => "OUT2 on now",
        0xD5 => "OUT2 off now",
        0xD6 => "Z steps now",
        0xD7 => "clear run flag",
        0xFD => "version",
        0xFE => "diagnostics",
        0xFF => "read position",
        _ => "?",
    }
}

fn hex(s: &str) -> Vec<u8> {
    s.split_whitespace().filter_map(|h| u8::from_str_radix(h, 16).ok()).collect()
}

fn i32s(b: &[u8]) -> [i32; 5] {
    std::array::from_fn(|i| i32::from_le_bytes([b[i * 4], b[i * 4 + 1], b[i * 4 + 2], b[i * 4 + 3]]))
}

/// Requests and their replies, plus the driver notes, in order.
pub fn parse(text: &str) -> (Vec<Txn>, Vec<(i64, String)>) {
    let mut txns: Vec<Txn> = vec![];
    let mut notes = vec![];
    let mut rx: Vec<u8> = vec![];
    let mut last_seq: Option<u8> = None;
    for line in text.lines() {
        let mut it = line.splitn(3, ' ');
        let (Some(t), Some(kind)) = (it.next(), it.next()) else { continue };
        let Ok(t) = t.parse::<i64>() else { continue };
        let rest = it.next().unwrap_or("");
        match kind {
            "W" => {
                let b = hex(rest);
                rx.clear();
                if b.len() != 24 {
                    notes.push((t, format!("write of {} bytes: {rest}", b.len())));
                    continue;
                }
                let seq = b[0x16];
                // A new frame with the previous sequence number: a retry.
                let retry = last_seq == Some(seq) && txns.last().is_some_and(|x| x.cmd == b[0x14] && x.p == i32s(&b));
                last_seq = Some(seq);
                txns.push(Txn { t_us: t, cmd: b[0x14], seq, p: i32s(&b), s: None, retry });
            }
            "R" => {
                rx.extend(hex(rest));
                if rx.len() >= 24 {
                    if let Some(x) = txns.last_mut() {
                        if x.s.is_none() {
                            x.s = Some((i32s(&rx), rx[0x15], rx[0x16]));
                        }
                    }
                    rx.drain(..24);
                }
            }
            "#" => notes.push((t, rest.to_string())),
            _ => {}
        }
    }
    (txns, notes)
}

/// Names of the set bits of the flags word (0xFE s2).
pub fn flag_names(f: u32) -> String {
    let mut v = vec![];
    let ins = f & 0xFF;
    if ins != 0 {
        v.push(format!("inputs {ins:08b}"));
    }
    for (bit, name) in [
        (0x100, "plasma-start"),
        (0x200, "rs485-frame"),
        (0x400, "rs485-ok"),
        (0x800, "rs485-bit7"),
        (0x1000, "arc-ok"),
        (0x2000, "thc-step-pending"),
        (0x4000, "thc-armed"),
        (0x8000, "0x8000"),
        (0x1_0000, "stopped"),
        (0x2_0000, "braking"),
        (0x4_0000, "out1"),
        (0x8_0000, "out2"),
        (0x10_0000, "params-loaded"),
        (0x20_0000, "run"),
        (0x40_0000, "0x400000"),
        (0x80_0000, "thc-raising"),
        (0x100_0000, "thc-lowering"),
    ] {
        if f & bit != 0 {
            v.push(name.to_string());
        }
    }
    let rest = f & !0x1FF_FFFF;
    if rest != 0 {
        v.push(format!("other {rest:#X}"));
    }
    v.join(" ")
}

fn params(x: &Txn) -> String {
    let p = x.p;
    match x.cmd {
        0x1E => format!("X {} Y {} Z {} A {} speed {}", p[0], p[1], p[2], p[3], p[4] & 0xFFFF),
        0x01 => format!("X {} Y {} thc {} speed {}", p[0], p[1], p[2], p[4] & 0xFFFF),
        0x02 => format!("Z {} speed {}", p[2], p[4] & 0xFFFF),
        0x09 => format!("touch + {} speed {}", p[2], p[4] & 0xFFFF),
        0x0C => format!("down to Z {} speed {} (p0 {} p1 {})", p[2], p[4] & 0xFFFF, p[0], p[1]),
        0x06 => format!("X {} Y {} Z {} A {}", p[0], p[1], p[2], p[3]),
        0x04 | 0x07 => format!("{}", p[4] & 0xFF_FFFF),
        0x0A => format!("{} x10", p[0]),
        0x1F => format!("Y {} A {} speed {}", p[1], p[3], p[4] & 0xFFFF),
        0xCA => format!("target {} V, arc scale {}, p2 {}, rate {} (p3 {})", p[0], p[1], p[2], p[4], p[3]),
        0xCD => format!("config {:#X}, mode {}, input polarity {:08b}", p[0], p[1], p[2]),
        0xC8 => format!("to speed {}", p[4] & 0xFFFF),
        0xD6 => format!("{} steps", p[2]),
        0xCE => format!("offset {}", p[0]),
        _ if p == [0; 5] => String::new(),
        _ => format!("p {:?}", p),
    }
}

fn reply(x: &Txn) -> String {
    let Some((s, st, ev)) = x.s else { return "no reply".into() };
    let mut r = match x.cmd {
        0xFD => format!("v{}.{}.{}", s[0], s[1], s[2]),
        0xFE => format!("arc {} V, aux {}, {}", s[0], s[1], flag_names(s[2] as u32)),
        _ => format!("X {} Y {} Z {} A {} queue {}", s[0], s[1], s[2], s[3], s[4]),
    };
    if st != 0 {
        let _ = write!(r, " STATUS {st:#04X}");
    }
    if ev != 0 {
        let _ = write!(r, " EVENT {ev}");
    }
    r
}

/// The log split at each program start (the clock restarts there).
pub fn sessions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for line in text.lines() {
        if line.contains("# start, process") || out.is_empty() {
            out.push(String::new());
        }
        let s = out.last_mut().unwrap();
        s.push_str(line);
        s.push('\n');
    }
    out
}

/// Plain-words listing, one section per program start. Polls and
/// diagnostics are shown only when their reply changes (`all`: every one).
pub fn render(text: &str, all: bool) -> String {
    let ss = sessions(text);
    if ss.len() <= 1 {
        return render_one(text, all);
    }
    let mut out = String::new();
    for (i, s) in ss.iter().enumerate() {
        let _ = writeln!(out, "\n=================== Session {} ===================", i + 1);
        out.push_str(&render_one(s, all));
    }
    out
}

fn render_one(text: &str, all: bool) -> String {
    let (txns, notes) = parse(text);
    let mut out = String::new();
    let mut ni = 0;
    let mut last_poll: Option<[i32; 5]> = None;
    let mut last_diag: Option<(i32, u32)> = None;
    let mut quiet = 0usize;
    let mut counts = std::collections::BTreeMap::<u8, usize>::new();
    let t0 = txns.first().map_or(0, |x| x.t_us);
    for x in &txns {
        while ni < notes.len() && notes[ni].0 <= x.t_us {
            let _ = writeln!(out, "{:>10.3}  # {}", (notes[ni].0 - t0) as f64 / 1e6, notes[ni].1);
            ni += 1;
        }
        *counts.entry(x.cmd).or_default() += 1;
        if !all {
            let s = x.s.map(|s| s.0);
            match x.cmd {
                0xC9 | 0xFF if !x.retry => {
                    if s == last_poll && x.s.is_some_and(|s| s.2 == 0) {
                        quiet += 1;
                        continue;
                    }
                    last_poll = s;
                }
                0xFE if !x.retry => {
                    // Arc volts within 1 V and the same flags: not shown.
                    let k = s.map(|s| (s[0], s[2] as u32));
                    let same = matches!((k, last_diag), (Some((v, f)), Some((v0, f0))) if f == f0 && (v - v0).abs() <= 1);
                    if same {
                        quiet += 1;
                        continue;
                    }
                    last_diag = k;
                }
                _ => {}
            }
        }
        if quiet > 0 {
            let _ = writeln!(out, "{:>10}  ({quiet} unchanged polls)", "");
            quiet = 0;
        }
        let _ = writeln!(
            out,
            "{:>10.3}  {:02X} {:<26} {:<48} -> {}{}",
            (x.t_us - t0) as f64 / 1e6,
            x.cmd,
            cmd_name(x.cmd),
            params(x),
            reply(x),
            if x.retry { "  (retry)" } else { "" }
        );
    }
    for (t, n) in &notes[ni..] {
        let _ = writeln!(out, "{:>10.3}  # {n}", (t - t0) as f64 / 1e6);
    }
    let _ = writeln!(out, "\nCommands sent:");
    for (c, n) in counts {
        let _ = writeln!(out, "  {c:02X} {:<28} {n}", cmd_name(c));
    }
    out
}

/// Every transaction as CSV, for charts and searching.
pub fn csv(text: &str) -> String {
    let mut out = String::from("session,t_s,cmd,name,seq,retry,p0,p1,p2,p3,p4,s0,s1,s2,s3,s4,status,event,flags\n");
    for (si, part) in sessions(text).iter().enumerate() {
    let (txns, _) = parse(part);
    let t0 = txns.first().map_or(0, |x| x.t_us);
    for x in &txns {
        let (s, st, ev) = x.s.unwrap_or(([0; 5], 0xEE, 0));
        let flags = if x.cmd == 0xFE { flag_names(s[2] as u32) } else { String::new() };
        let _ = writeln!(
            out,
            "{},{:.6},{:#04X},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            si + 1,
            (x.t_us - t0) as f64 / 1e6,
            x.cmd,
            cmd_name(x.cmd).replace(",", ";"),
            x.seq,
            x.retry as u8,
            x.p[0], x.p[1], x.p[2], x.p[3], x.p[4],
            s[0], s[1], s[2], s[3], s[4],
            st,
            ev,
            flags
        );
    }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(cmd: u8, seq: u8, p: [i32; 5]) -> String {
        let mut b = [0u8; 24];
        for i in 0..5 {
            b[i * 4..i * 4 + 4].copy_from_slice(&p[i].to_le_bytes());
        }
        b[0x14] = cmd;
        b[0x15] = 1;
        b[0x16] = seq;
        b[0x17] = b[..0x17].iter().fold(0x55u8, |a, &x| a.wrapping_add(x));
        b.iter().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn decodes_a_thc_cut_snippet() {
        let log = [
            "10 # start, process 1, real DLL loaded".to_string(),
            format!("100 W {}", frame(0xCA, 1, [120, 569, 7, 0, 30])),
            format!("200 R {}", frame(0, 0, [0; 5])),
            format!("300 W {}", frame(0xFE, 2, [0; 5])),
            format!("400 R {}", frame(0, 0, [118, 9999, 0x10_4500, 0, 0])),
            format!("500 W {}", frame(0xFE, 2, [0; 5])),
            format!("600 R {}", frame(0, 0, [118, 9999, 0x10_4500, 0, 0])),
        ]
        .join("\n");
        let (t, n) = parse(&log);
        assert_eq!(t.len(), 3);
        assert_eq!(n.len(), 1);
        assert!(t[2].retry);
        let r = render(&log, false);
        assert!(r.contains("target 120 V, arc scale 569, p2 7, rate 30"), "{r}");
        assert!(r.contains("thc-armed"), "{r}");
        assert!(csv(&log).lines().count() == 4);
    }
}
