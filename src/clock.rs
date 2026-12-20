use std::ffi::c_char;
use std::io;

const TIMESTAMP_FORMAT: &std::ffi::CStr = c"%Y%m%d-%H%M%S";
const TIMESTAMP_BUFFER_LEN: usize = 32;

/// Current local time formatted as YYYYMMDD-HHMMSS
pub fn local_timestamp() -> io::Result<String> {
    // SAFETY: every pointer passed below refers to a live local value, and
    //  `localtime_r` and `strftime` only write inside the buffers they are given.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut parts: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut parts).is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = [0u8; TIMESTAMP_BUFFER_LEN];
        let written = libc::strftime(
            buffer.as_mut_ptr().cast::<c_char>(),
            buffer.len(),
            TIMESTAMP_FORMAT.as_ptr(),
            &parts,
        );
        if written == 0 {
            return Err(io::Error::other("could not format the local time"));
        }
        String::from_utf8(buffer[..written].to_vec()).map_err(io::Error::other)
    }
}
