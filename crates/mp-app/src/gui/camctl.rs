//! Webcam picture controls – exposure, focus, white balance, brightness… –
//! through the camera driver's own controls (DirectShow `IAMCameraControl`
//! and `IAMVideoProcAmp` on the Media Foundation source). Each can be
//! automatic (the camera decides) or a fixed value.

/// One control the camera has, as read from it.
#[derive(Debug, Clone, PartialEq)]
pub struct CtlInfo {
    /// Key saved in machine.toml ("exposure").
    pub key: &'static str,
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
    pub value: i32,
    pub auto: bool,
    pub can_auto: bool,
}

/// (key, label, camera control (true) or picture amp (false), property id)
pub const CONTROLS: [(&str, &str, bool, i32); 12] = [
    ("exposure", "Exposure", true, 4),
    ("focus", "Focus", true, 6),
    ("zoom", "Zoom", true, 3),
    ("brightness", "Brightness", false, 0),
    ("contrast", "Contrast", false, 1),
    ("saturation", "Saturation", false, 3),
    ("sharpness", "Sharpness", false, 4),
    ("gamma", "Gamma", false, 5),
    ("white_balance", "White balance", false, 7),
    ("gain", "Gain", false, 9),
    ("backlight", "Backlight comp.", false, 8),
    ("hue", "Hue", false, 2),
];

const FLAG_AUTO: i32 = 1;
const FLAG_MANUAL: i32 = 2;

#[cfg(windows)]
mod imp {
    use super::*;
    use windows::core::Interface;
    use windows::Win32::Media::DirectShow::{IAMCameraControl, IAMVideoProcAmp};
    use windows::Win32::Media::MediaFoundation::{
        IMFActivate, IMFAttributes, IMFMediaSource, MFCreateAttributes, MFEnumDeviceSources, MFStartup, MFSTARTUP_NOSOCKET, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
        MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_VERSION,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};

    fn e(x: windows::core::Error) -> String {
        x.message().to_string()
    }

    /// Open camera `dev` (Windows order) as a media source.
    fn open(dev: u32) -> Result<IMFMediaSource, String> {
        unsafe {
            // Same apartment as nokhwa uses on this thread.
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).map_err(e)?;
            let mut attr: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attr, 1).map_err(e)?;
            let attr = attr.ok_or("no attributes")?;
            attr.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID).map_err(e)?;
            let mut arr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut n = 0u32;
            MFEnumDeviceSources(&attr, &mut arr, &mut n).map_err(e)?;
            let mut list: Vec<Option<IMFActivate>> = (0..n as usize).map(|i| std::ptr::read(arr.add(i))).collect();
            if !arr.is_null() {
                CoTaskMemFree(Some(arr as *const _));
            }
            let act = list.get_mut(dev as usize).and_then(|a| a.take()).ok_or_else(|| format!("camera {} not found", dev + 1))?;
            act.ActivateObject::<IMFMediaSource>().map_err(e)
        }
    }

    fn with<R>(dev: u32, f: impl FnOnce(&IAMCameraControl, &IAMVideoProcAmp) -> R) -> Result<R, String> {
        let src = open(dev)?;
        let r = (|| {
            let cc: IAMCameraControl = src.cast().map_err(e)?;
            let pa: IAMVideoProcAmp = src.cast().map_err(e)?;
            Ok::<R, String>(f(&cc, &pa))
        })();
        unsafe {
            let _ = src.Shutdown();
        }
        r
    }

    pub fn read_all(dev: u32) -> Result<Vec<CtlInfo>, String> {
        with(dev, |cc, pa| {
            let mut out = vec![];
            for (key, label, is_cc, id) in CONTROLS {
                let (mut min, mut max, mut step, mut def, mut caps, mut val, mut flags) = (0, 0, 0, 0, 0, 0, 0);
                let ok = unsafe {
                    if is_cc {
                        cc.GetRange(id, &mut min, &mut max, &mut step, &mut def, &mut caps).is_ok() && cc.Get(id, &mut val, &mut flags).is_ok()
                    } else {
                        pa.GetRange(id, &mut min, &mut max, &mut step, &mut def, &mut caps).is_ok() && pa.Get(id, &mut val, &mut flags).is_ok()
                    }
                };
                if ok && max > min && caps & FLAG_MANUAL != 0 {
                    out.push(CtlInfo { key, label, min, max, step: step.max(1), default: def, value: val, auto: flags & FLAG_AUTO != 0, can_auto: caps & FLAG_AUTO != 0 });
                }
            }
            out
        })
    }

    pub fn apply(dev: u32, sets: &[(String, bool, i32)]) -> Result<(), String> {
        with(dev, |cc, pa| {
            let mut err = None;
            for (key, auto, value) in sets {
                let Some(&(_, label, is_cc, id)) = CONTROLS.iter().find(|c| c.0 == key) else { continue };
                let flags = if *auto { FLAG_AUTO } else { FLAG_MANUAL };
                let r = unsafe { if is_cc { cc.Set(id, *value, flags) } else { pa.Set(id, *value, flags) } };
                if let Err(x) = r {
                    err = Some(format!("{label}: {}", e(x)));
                }
            }
            match err {
                Some(x) => Err(x),
                None => Ok(()),
            }
        })?
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;
    pub fn read_all(_dev: u32) -> Result<Vec<CtlInfo>, String> {
        Err("camera controls need Windows".into())
    }
    pub fn apply(_dev: u32, _sets: &[(String, bool, i32)]) -> Result<(), String> {
        Err("camera controls need Windows".into())
    }
}

/// Controls camera `dev` has, with their ranges and values now.
pub fn read_all(dev: u32) -> Result<Vec<CtlInfo>, String> {
    imp::read_all(dev)
}

/// Set controls: (key, automatic, value).
pub fn apply(dev: u32, sets: &[(String, bool, i32)]) -> Result<(), String> {
    imp::apply(dev, sets)
}
