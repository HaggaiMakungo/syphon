//! Dragging a finished file out of the window, the way Explorer does it.

use std::path::Path;
use windows::core::{Result, HSTRING};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{IDropSource, DROPEFFECT_COPY, DROPEFFECT_MOVE};
use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop};

/// What Explorer itself would put on the pointer for this file.
fn data_object(path: &Path) -> Result<IDataObject> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        item.BindToHandler(None, &BHID_DataObject)
    }
}

/// Drags the file until it is dropped or let go. For the window's own thread, with the button still down.
pub fn start(window: HWND, path: &Path) -> Result<()> {
    let data = data_object(path)?;
    // Windows supplies the pointer and its image.
    unsafe { SHDoDragDrop(Some(window), &data, None::<&IDropSource>, DROPEFFECT_COPY | DROPEFFECT_MOVE)? };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::{OleInitialize, CF_HDROP};

    #[test]
    fn a_file_that_is_there_can_be_picked_up_and_a_missing_one_cannot() {
        let dir = std::env::temp_dir().join(format!("syphon-drag-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a b.txt");
        std::fs::write(&file, "x").unwrap();
        let files = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        unsafe {
            OleInitialize(None).unwrap();
            assert!(data_object(&file).unwrap().QueryGetData(&files).is_ok());
            assert!(data_object(&dir.join("gone.txt")).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
