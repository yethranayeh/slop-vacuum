use std::ffi::{CStr, c_char};
use std::io;

/// For example 20261220-113000
pub const COMPACT: &CStr = c"%Y%m%d-%H%M%S";
/// For example 2026-12-20T11:30:00+0100
pub const ISO_8601: &CStr = c"%Y-%m-%dT%H:%M:%S%z";
const TIMESTAMP_BUFFER_LEN: usize = 32;

/// Current local time in one of the formats above
pub fn local_time(format: &CStr) -> io::Result<String> {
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
            format.as_ptr(),
            &parts,
        );
        if written == 0 {
            return Err(io::Error::other("could not format the local time"));
        }
        String::from_utf8(buffer[..written].to_vec()).map_err(io::Error::other)
    }
}
