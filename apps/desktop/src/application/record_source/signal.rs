//! Short meter samples only. No playback buffers or microphone access.
use super::Candidates;
use std::collections::{HashMap, HashSet};
use windows::{
    Win32::{
        Foundation::CloseHandle,
        Media::Audio::{Endpoints::IAudioMeterInformation, *},
        System::{Com::*, Diagnostics::ToolHelp::*},
    },
    core::Interface,
};

pub(super) fn audible() -> HashSet<u32> {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return HashSet::new();
        }
        let result = sample().unwrap_or_default();
        CoUninitialize();
        result
    }
}
fn sample() -> windows::core::Result<HashSet<u32>> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut meters = vec![];
        for i in 0..devices.GetCount()? {
            let Ok(device) = devices.Item(i) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(list) = manager.GetSessionEnumerator() else {
                continue;
            };
            for j in 0..list.GetCount().unwrap_or(0) {
                let Ok(session) = list.GetSession(j) else {
                    continue;
                };
                if session.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(pid) = session
                    .cast::<IAudioSessionControl2>()
                    .and_then(|s| s.GetProcessId())
                else {
                    continue;
                };
                if let Ok(meter) = session.cast::<IAudioMeterInformation>() {
                    meters.push((pid, meter));
                }
            }
        }
        let mut found = HashSet::new();
        for n in 0..4 {
            for (id, m) in &meters {
                if m.GetPeakValue().unwrap_or_default() > 0.001 {
                    found.insert(*id);
                }
            }
            if found.len() == meters.len() || n == 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(found)
    }
}

// Only promote a child to a visible same-executable ancestor. Never use the
// shell, a launcher, or an unrelated browser instance as its capture root.
pub(super) fn roots(rows: &Candidates, active: &[u32]) -> HashMap<u32, u32> {
    let mut parents = HashMap::new();
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return parents;
        };
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(h, &mut e);
        while ok.is_ok() {
            parents.insert(e.th32ProcessID, e.th32ParentProcessID);
            ok = Process32NextW(h, &mut e);
        }
        let _ = CloseHandle(h);
    }
    let mut roots = HashMap::new();
    for &id in active {
        let Some(c) = rows.get(&id) else { continue };
        if super::media(&c.name).is_none() {
            continue;
        }
        let mut cur = id;
        for _ in 0..12 {
            let Some(&p) = parents.get(&cur) else { break };
            if p == 0 || p == id {
                break;
            }
            if let Some(parent) = rows.get(&p) {
                if parent.name.eq_ignore_ascii_case(&c.name) {
                    roots.insert(id, p);
                }
                break;
            }
            cur = p;
        }
    }
    roots
}
