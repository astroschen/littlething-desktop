use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadphoneState {
    pub connected: bool,
    pub device_name: String,
    pub audio_active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub position: f64,
    pub lyrics: String,
}

impl Default for HeadphoneState {
    fn default() -> Self {
        Self {
            connected: false,
            device_name: String::new(),
            audio_active: false,
            playing: false,
            title: String::new(),
            artist: String::new(),
            position: 0.0,
            lyrics: String::new(),
        }
    }
}

pub fn poll_headphone_state(fetch_now_playing: bool) -> HeadphoneState {
    #[cfg(target_os = "macos")]
    {
        return macos::poll(fetch_now_playing);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = fetch_now_playing;
        return win32::poll();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = fetch_now_playing;
        HeadphoneState::default()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::HeadphoneState;
    use std::ffi::c_void;
    use std::process::Command;

    #[repr(C)]
    struct AudioObjectPropertyAddress {
        m_selector: u32,
        m_scope: u32,
        m_element: u32,
    }

    type AudioObjectID = u32;
    type CFTypeRef = *const c_void;
    type CFStringRef = *const c_void;

    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
            out_data: *mut c_void,
        ) -> i32;
        fn AudioObjectGetPropertyDataSize(
            in_object_id: AudioObjectID,
            in_address: *const AudioObjectPropertyAddress,
            in_qualifier_data_size: u32,
            in_qualifier_data: *const c_void,
            io_data_size: *mut u32,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: CFTypeRef);
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut i8,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFArrayGetCount(the_array: CFTypeRef) -> isize;
        fn CFArrayGetValueAtIndex(the_array: CFTypeRef, idx: isize) -> CFTypeRef;
        fn CFNumberGetValue(the_number: CFTypeRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    }

    const K_AUDIO_OBJECT_SYSTEM_OBJECT: u32 = 1;
    const K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE: u32 = 0x644F_7574; // 'dOut'
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL: u32 = 0x676C_6F62; // 'glob'
    const K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT: u32 = 0x6F75_7470; // 'outp'
    const K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN: u32 = 0;

    const K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE: u32 = 0x7472_616E; // 'tran'
    const K_AUDIO_DEVICE_PROPERTY_DATA_SOURCE: u32 = 0x7373_7263; // 'ssrc'
    const K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING: u32 = 0x6C6E_616D; // 'lnam'
    const K_AUDIO_DEVICE_PROPERTY_IS_RUNNING_SOMEWHERE: u32 = 0x676F_6E65; // 'gone'

    // 「系统里有没有 app 正在输出音频」—— 进程表那套。
    //
    // ⚠️ 'prs ' 这个四字码是**手抄**的 CoreAudio 常量，没在本机验证过
    //   （开发机是 Windows）。写错了不会崩：AudioObjectGetPropertyDataSize
    //   会返回非 0，我们就把这一路整个降级掉（返回 None），
    //   改用下面的 is_running_somewhere 兜底。
    //   真正要紧的是**别把失败当成「没有声音」** —— 那是两个方向的问题。
    const K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST: u32 = 0x7072_7320; // 'prs '
    const K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_OUTPUT: u32 = 0x7269_6F75; // 'riou'

    const K_AUDIO_DEVICE_TRANSPORT_BLUETOOTH: u32 = 0x626C_7565; // 'blue'
    const K_AUDIO_DEVICE_TRANSPORT_BLUETOOTH_LE: u32 = 0x626C_6561; // 'blea'
    const K_DATA_SOURCE_HEADPHONES: u32 = 0x6864_706E; // 'hdpn'
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: i32 = 3;

    unsafe fn get_u32(obj: AudioObjectID, selector: u32, scope: u32) -> Option<u32> {
        let addr = AudioObjectPropertyAddress {
            m_selector: selector,
            m_scope: scope,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut val: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = AudioObjectGetPropertyData(
            obj,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            &mut val as *mut u32 as *mut c_void,
        );
        if status == 0 {
            Some(val)
        } else {
            None
        }
    }

    unsafe fn get_device_name(dev: AudioObjectID) -> String {
        let addr = AudioObjectPropertyAddress {
            m_selector: K_AUDIO_DEVICE_PROPERTY_DEVICE_NAME_CFSTRING,
            m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
        };
        let mut cf_str: CFStringRef = std::ptr::null();
        let mut size = std::mem::size_of::<CFStringRef>() as u32;
        let status = AudioObjectGetPropertyData(
            dev,
            &addr,
            0,
            std::ptr::null(),
            &mut size,
            &mut cf_str as *mut CFStringRef as *mut c_void,
        );
        if status != 0 || cf_str.is_null() {
            return String::new();
        }
        let mut buf = [0i8; 256];
        let ok = CFStringGetCString(
            cf_str,
            buf.as_mut_ptr(),
            buf.len() as isize,
            K_CF_STRING_ENCODING_UTF8,
        );
        CFRelease(cf_str);
        if ok {
            std::ffi::CStr::from_ptr(buf.as_ptr())
                .to_str()
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        }
    }

    fn is_headphone_name(name: &str) -> bool {
        let low = name.to_ascii_lowercase();
        low.contains("airpods")
            || low.contains("headphone")
            || low.contains("earphone")
            || low.contains("headset")
            || low.contains("beats")
            || low.contains("buds")
            || low.contains("earbuds")
            || name.contains("耳机")
    }

    fn detect_headphone() -> (bool, String, bool) {
        unsafe {
            let Some(dev) = get_u32(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                K_AUDIO_HARDWARE_PROPERTY_DEFAULT_OUTPUT_DEVICE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            ) else {
                return (false, String::new(), false);
            };
            if dev == 0 {
                return (false, String::new(), false);
            }
            let name = get_device_name(dev);
            let transport = get_u32(
                dev,
                K_AUDIO_DEVICE_PROPERTY_TRANSPORT_TYPE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            )
            .unwrap_or(0);
            let data_src = get_u32(
                dev,
                K_AUDIO_DEVICE_PROPERTY_DATA_SOURCE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_OUTPUT,
            )
            .unwrap_or(0);
            let running = get_u32(
                dev,
                K_AUDIO_DEVICE_PROPERTY_IS_RUNNING_SOMEWHERE,
                K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
            )
            .unwrap_or(0)
                != 0;

            let is_bt = transport == K_AUDIO_DEVICE_TRANSPORT_BLUETOOTH
                || transport == K_AUDIO_DEVICE_TRANSPORT_BLUETOOTH_LE;
            let is_jack = data_src == K_DATA_SOURCE_HEADPHONES;
            let connected = is_bt || is_jack || is_headphone_name(&name);
            (connected, name, running)
        }
    }

    /// 「系统里有没有 app 真的在输出音频」。
    ///
    /// 走 CoreAudio 的进程表：`'prs '` 列出所有在出声的进程对象，
    /// 再逐个问 `'riou'`（is running output）。
    ///
    /// 为什么光看 is_running_somewhere 不够：
    /// 那个属性挂在**设备**上 —— 蓝牙音箱插着不动也经常报 true，
    /// 于是「没人放音乐也在飘音符」。进程表说的是
    /// 「这个进程真的在推音频」，准得多。
    ///
    /// 任何一步失败都返回 None，调用方退回 is_running_somewhere。
    /// **失败 ≠ 没声音**：把探测失败当成「安静」，音符就永远不出现了。
    fn any_process_output_running() -> Option<bool> {
        unsafe {
            let addr = AudioObjectPropertyAddress {
                m_selector: K_AUDIO_HARDWARE_PROPERTY_PROCESS_OBJECT_LIST,
                m_scope: K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                m_element: K_AUDIO_OBJECT_PROPERTY_ELEMENT_MAIN,
            };
            let mut size: u32 = 0;
            let rc = AudioObjectGetPropertyDataSize(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                std::ptr::null(),
                &mut size,
            );
            if rc != 0 || size == 0 {
                return None;
            }
            let mut arr: CFTypeRef = std::ptr::null();
            let mut size2 = std::mem::size_of::<CFTypeRef>() as u32;
            let rc = AudioObjectGetPropertyData(
                K_AUDIO_OBJECT_SYSTEM_OBJECT,
                &addr,
                0,
                std::ptr::null(),
                &mut size2,
                &mut arr as *mut CFTypeRef as *mut c_void,
            );
            if rc != 0 || arr.is_null() {
                return None;
            }
            let count = CFArrayGetCount(arr);
            let mut any = false;
            for i in 0..count {
                let num = CFArrayGetValueAtIndex(arr, i);
                if num.is_null() {
                    continue;
                }
                let mut id: i32 = 0;
                if !CFNumberGetValue(
                    num,
                    K_CF_NUMBER_SINT32_TYPE,
                    &mut id as *mut i32 as *mut c_void,
                ) {
                    continue;
                }
                let running = get_u32(
                    id as u32,
                    K_AUDIO_PROCESS_PROPERTY_IS_RUNNING_OUTPUT,
                    K_AUDIO_OBJECT_PROPERTY_SCOPE_GLOBAL,
                );
                if running.unwrap_or(0) != 0 {
                    any = true;
                    break;
                }
            }
            CFRelease(arr);
            Some(any)
        }
    }

    fn query_apple_music() -> Option<(String, String, f64, String)> {
        let script = r#"
on run
  if application "Music" is running then
    try
      tell application "Music"
        if player state is playing then
          set tName to ""
          set tArtist to ""
          set tLyrics to ""
          set tPos to 0
          try
            set tName to name of current track
          end try
          try
            set tArtist to artist of current track
          end try
          try
            set tPos to player position
          end try
          try
            set tLyrics to lyrics of current track
          end try
          return "1" & linefeed & tName & linefeed & tArtist & linefeed & (tPos as text) & linefeed & tLyrics
        end if
      end tell
    on error errMsg number errNum
      return "ERR" & linefeed & (errNum as text) & ": " & errMsg
    end try
  end if
  return "0"
end run
"#;
        let out = Command::new("osascript").arg("-e").arg(script).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !stderr.trim().is_empty() || text.starts_with("ERR") {
            crate::config::debug_log(&format!(
                "apple_music err: stdout={} stderr={}",
                text.trim(),
                stderr.trim()
            ));
            return None;
        }
        if !out.status.success() {
            return None;
        }
        let mut lines = text.splitn(5, '\n');
        if lines.next().map(|s| s.trim() == "1") != Some(true) {
            return None;
        }
        let title = lines.next().unwrap_or("").trim().to_string();
        let artist = lines.next().unwrap_or("").trim().to_string();
        let pos: f64 = lines
            .next()
            .unwrap_or("0")
            .trim()
            .parse()
            .unwrap_or(0.0);
        let lyrics = lines.next().unwrap_or("").trim().to_string();
        Some((title, artist, pos, lyrics))
    }

    fn query_spotify() -> Option<(String, String, f64, String)> {
        let running = Command::new("pgrep")
            .args(["-x", "Spotify"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !running {
            return None;
        }
        let script = r#"
tell application "Spotify"
  if player state is playing then
    return "1" & linefeed & (name of current track) & linefeed & (artist of current track) & linefeed & (player position as text)
  end if
end tell
return "0"
"#;
        let out = Command::new("osascript").arg("-e").arg(script).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.splitn(4, '\n');
        if lines.next().map(|s| s.trim() == "1") != Some(true) {
            return None;
        }
        let title = lines.next().unwrap_or("").trim().to_string();
        let artist = lines.next().unwrap_or("").trim().to_string();
        let pos: f64 = lines
            .next()
            .unwrap_or("0")
            .trim()
            .parse()
            .unwrap_or(0.0);
        Some((title, artist, pos, String::new()))
    }

    fn clean_title(title: &str) -> String {
        let mut s = title.to_string();
        for (open, close) in [('(', ')'), ('（', '）'), ('[', ']'), ('【', '】')] {
            while let Some(i) = s.find(open) {
                if let Some(j) = s[i..].find(close) {
                    let inner = s[i + open.len_utf8()..i + j].to_ascii_lowercase();
                    if inner.contains("live")
                        || inner.contains("现场")
                        || inner.contains("feat")
                        || inner.contains("remaster")
                        || inner.contains("remix")
                        || inner.contains("ver")
                    {
                        s.replace_range(i..i + j + close.len_utf8(), "");
                        continue;
                    }
                }
                break;
            }
        }
        s.trim().to_string()
    }

    fn url_encode(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    }

    fn fetch_netease_lrc(title: &str, artist: &str) -> Option<String> {
        let query = format!("{} {}", clean_title(title), artist).trim().to_string();
        let search_url = format!(
            "https://music.163.com/api/search/get?s={}&type=1&limit=3",
            url_encode(&query)
        );
        let out = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "4",
                "-H",
                "User-Agent: Mozilla/5.0",
                "-H",
                "Referer: https://music.163.com/",
                &search_url,
            ])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let songs = val.get("result")?.get("songs")?.as_array()?;
        let sid = songs.first()?.get("id")?.as_u64()?;
        let lyric_url = format!(
            "https://music.163.com/api/song/lyric?id={}&lv=1&tv=-1",
            sid
        );
        let out2 = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "4",
                "-H",
                "User-Agent: Mozilla/5.0",
                "-H",
                "Referer: https://music.163.com/",
                &lyric_url,
            ])
            .output()
            .ok()?;
        if !out2.status.success() {
            return None;
        }
        let val2: serde_json::Value = serde_json::from_slice(&out2.stdout).ok()?;
        let lrc = val2.get("lrc")?.get("lyric")?.as_str()?.trim().to_string();
        if lrc.is_empty() {
            None
        } else {
            Some(lrc)
        }
    }

    fn fetch_lrclib_lrc(title: &str, artist: &str) -> Option<String> {
        let clean = clean_title(title);
        let url = format!(
            "https://lrclib.net/api/search?track_name={}&artist_name={}",
            url_encode(&clean),
            url_encode(artist)
        );
        let out = Command::new("curl")
            .args(["-sS", "--max-time", "4", &url])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let list: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).ok()?;
        for item in &list {
            if let Some(s) = item.get("syncedLyrics").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            }
        }
        for item in &list {
            if let Some(s) = item.get("plainLyrics").and_then(|v| v.as_str()) {
                if !s.trim().is_empty() {
                    return Some(s.trim().to_string());
                }
            }
        }
        None
    }

    fn resolve_lyrics(title: &str, artist: &str, embedded: String) -> String {
        if !embedded.trim().is_empty() {
            return embedded;
        }
        if title.trim().is_empty() {
            return String::new();
        }
        static CACHE: std::sync::OnceLock<std::sync::Mutex<(String, String)>> =
            std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(|| std::sync::Mutex::new((String::new(), String::new())));
        let key = format!("{}\0{}", title, artist);
        {
            let guard = cache.lock().unwrap();
            if guard.0 == key {
                return guard.1.clone();
            }
        }
        let fetched = fetch_lrclib_lrc(title, artist)
            .or_else(|| fetch_netease_lrc(title, artist))
            .unwrap_or_default();
        let mut guard = cache.lock().unwrap();
        *guard = (key, fetched.clone());
        fetched
    }

    fn query_now_playing() -> (bool, String, String, f64, String) {
        if let Some((title, artist, pos, lyrics)) = query_apple_music() {
            let resolved = resolve_lyrics(&title, &artist, lyrics);
            return (true, title, artist, pos, resolved);
        }
        if let Some((title, artist, pos, lyrics)) = query_spotify() {
            let resolved = resolve_lyrics(&title, &artist, lyrics);
            return (true, title, artist, pos, resolved);
        }
        (false, String::new(), String::new(), 0.0, String::new())
    }

    pub fn poll(fetch_now_playing: bool) -> HeadphoneState {
        let (connected, device_name, device_running) = detect_headphone();

        // 「机器在出声吗」—— 两路取或：
        //   1) 进程表（准）：确实有 app 在推音频；
        //   2) 默认输出设备在跑（粗，但到处都能用）。
        // 进程表探测失败就只用第 2 路 —— 失败不等于安静。
        let process_running = any_process_output_running();
        let audio_active = match process_running {
            Some(v) => v || device_running,
            None => device_running,
        };

        // ⚠️ 这里**不能**因为「没插耳机」就早退。
        //   老代码在这儿 return，把 audio_active 写死成 false ——
        //   于是「没插耳机时机器在放音乐」这件事，小猫永远不知道。
        //   现在没耳机照样报 audio_active，飘音符才有依据。
        if !connected && !audio_active {
            return HeadphoneState {
                connected: false,
                device_name,
                audio_active: false,
                ..Default::default()
            };
        }
        if !fetch_now_playing {
            return HeadphoneState {
                connected,
                device_name,
                audio_active,
                ..Default::default()
            };
        }
        let (playing, title, artist, position, lyrics) = query_now_playing();
        HeadphoneState {
            connected,
            device_name,
            audio_active: audio_active || playing,
            playing,
            title,
            artist,
            position,
            lyrics,
        }
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    use super::HeadphoneState;
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
    use windows::Win32::Media::Audio::{
        eMultimedia, eRender, Headphones, Headset, IMMDeviceEnumerator, MMDeviceEnumerator,
        PKEY_AudioEndpoint_FormFactor,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED, STGM_READ,
    };

    /// 「现在有没有声音」—— 默认输出设备的峰值表。
    ///
    /// 0.0 = 静音，1.0 = 满刻度。阈值取 0.001（大约 -60 dBFS）：
    /// 再低就听不见了，飘音符也就没意义。
    ///
    /// 拿不到（老系统 / 驱动抽风）就返回 None —— 调用方退回老行为，
    /// **别把「测不到」当成「安静」**。
    fn peak_level() -> Option<f32> {
        unsafe {
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return None;
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
                return None;
            };
            let Ok(meter) = device.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None) else {
                return None;
            };
            meter.GetPeakValue().ok()
        }
    }

    pub fn poll() -> HeadphoneState {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            else {
                return HeadphoneState::default();
            };
            let Ok(device) = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) else {
                return HeadphoneState::default();
            };
            let Ok(store) = device.OpenPropertyStore(STGM_READ) else {
                return HeadphoneState::default();
            };
            let mut connected = false;
            if let Ok(prop) = store.GetValue(&PKEY_AudioEndpoint_FormFactor) {
                if let Ok(ff) = u32::try_from(&prop) {
                    if ff == Headphones.0 as u32 || ff == Headset.0 as u32 {
                        connected = true;
                    }
                }
            }
            let mut device_name = String::new();
            if let Ok(prop) = store.GetValue(&PKEY_Device_FriendlyName) {
                if let Ok(s) = prop.to_string().parse::<String>() {
                    device_name = s;
                }
            }
            if !connected {
                let low = device_name.to_ascii_lowercase();
                if low.contains("headphone")
                    || low.contains("headset")
                    || low.contains("airpods")
                    || low.contains("earphone")
                    || device_name.contains("耳机")
                {
                    connected = true;
                }
            }
            HeadphoneState {
                connected,
                device_name,
                // ⚠️ 老代码写的是 `audio_active: connected` —— 意思是
                //   「插着耳机就当有声音」，于是没放音乐也在飘音符。
                //   现在看真正的峰值：静音就是 0。
                //   峰值表拿不到就退回老行为（宁可多飘，别不飘）。
                audio_active: match peak_level() {
                    Some(p) => p > 0.001,
                    None => connected,
                },
                ..Default::default()
            }
        }
    }
}
