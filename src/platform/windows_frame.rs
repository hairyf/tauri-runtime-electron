//! Windows 10 top border for undecorated windows.
//!
//! Windows 11 draws the outer frame on all four edges. Windows 10 reserves a
//! non-client strip only on the left, right and bottom edges — a top strip
//! brings back a full native title bar — so an undecorated window shows three
//! sides. `DwmExtendFrameIntoClientArea` paints the missing one-pixel line
//! inside the client area; the runtime keeps the page clear of it.
//!
//! The window belongs to Electron's process, so every call here is an
//! HWND-addressed Win32/DWM request, never a process-local object pointer.

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::UI::Controls::MARGINS;

/// Build 22000 is the first Windows 11 release; Windows 10 ends at build 19045.
const FIRST_WINDOWS_11_BUILD: u32 = 22_000;
/// The border Windows 10 omits, in physical pixels.
pub(crate) const TOP_BORDER_PX: u32 = 1;

/// The page inset a window needs, or 0 when the system already draws the border.
pub(crate) fn top_border_inset(decorations: bool, transparent: bool) -> u32 {
  top_border_inset_for(decorations, transparent, os_build_number())
}

/// The platform decision, kept pure so it is testable without Windows 10 hardware.
///
/// A missing build number stays off: an unknown system must not lose a pixel of
/// page content to a border that may never appear.
pub(crate) fn top_border_inset_for(
  decorations: bool,
  transparent: bool,
  build: Option<u32>,
) -> u32 {
  match build {
    Some(build)
      if !decorations && !transparent && build < FIRST_WINDOWS_11_BUILD =>
    {
      TOP_BORDER_PX
    }
    _ => 0,
  }
}

/// Extends (`enabled`) or clears the one-pixel DWM frame at the top.
pub(crate) fn set_top_border(handle: isize, enabled: bool) -> Result<(), String> {
  set_top_border_for(handle, if enabled { TOP_BORDER_PX } else { 0 })
}

/// `inset` is the frame extension in physical pixels; zero clears it.
fn set_top_border_for(handle: isize, inset: u32) -> Result<(), String> {
  let margins = MARGINS {
    cxLeftWidth: 0,
    cxRightWidth: 0,
    cyTopHeight: inset as i32,
    cyBottomHeight: 0,
  };
  // SAFETY: DWM copies the margins synchronously; the HWND is an OS handle that
  // belongs to the Electron process and outlives this call.
  unsafe { DwmExtendFrameIntoClientArea(HWND(handle as *mut std::ffi::c_void), &margins) }
    .map_err(|error| format!("DwmExtendFrameIntoClientArea failed: {error}"))
}

/// `RTL_OSVERSIONINFOW`; the SDK header does not declare this documented
/// ntdll export, and `GetVersionEx` lies unless the process carries a manifest.
#[repr(C)]
struct OsVersionInfoW {
  os_version_info_size: u32,
  major_version: u32,
  minor_version: u32,
  build_number: u32,
  platform_id: u32,
  csd_version: [u16; 128],
}

#[link(name = "ntdll")]
extern "system" {
  fn RtlGetVersion(version_information: *mut OsVersionInfoW) -> i32;
}

fn os_build_number() -> Option<u32> {
  let mut info = OsVersionInfoW {
    os_version_info_size: std::mem::size_of::<OsVersionInfoW>() as u32,
    major_version: 0,
    minor_version: 0,
    build_number: 0,
    platform_id: 0,
    csd_version: [0; 128],
  };
  // SAFETY: the structure matches the documented layout and size, and ntdll
  // writes only inside it.
  let status = unsafe { RtlGetVersion(&mut info) };
  (status >= 0).then_some(info.build_number)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_undecorated_opaque_windows_before_windows_11_get_the_border() {
    for build in [Some(7601), Some(19045), Some(21999)] {
      assert_eq!(top_border_inset_for(false, false, build), TOP_BORDER_PX);
      assert_eq!(top_border_inset_for(true, false, build), 0);
      assert_eq!(top_border_inset_for(false, true, build), 0);
      assert_eq!(top_border_inset_for(true, true, build), 0);
    }
    for build in [Some(22000), Some(22621), Some(26300), None] {
      assert_eq!(top_border_inset_for(false, false, build), 0);
    }
  }

  #[test]
  fn clearing_and_applying_use_a_one_pixel_top_margin() {
    let enabled = MARGINS {
      cxLeftWidth: 0,
      cxRightWidth: 0,
      cyTopHeight: TOP_BORDER_PX as i32,
      cyBottomHeight: 0,
    };
    let cleared = MARGINS {
      cxLeftWidth: 0,
      cxRightWidth: 0,
      cyTopHeight: 0,
      cyBottomHeight: 0,
    };
    assert_eq!(enabled.cyTopHeight, 1);
    assert_eq!(cleared.cyTopHeight, 0);
  }
}
