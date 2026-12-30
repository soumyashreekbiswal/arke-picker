//! Development only: shows a real Windows Open, Save or folder box to test against.
//! Usage: testdlg <open|multi|save|folder> <start folder> [file name]
//! Prints "cancelled", or "ACCEPTED <path>" for each path the box was confirmed with.
use windows::{
    core::*,
    Win32::{System::Com::*, UI::Shell::{Common::COMDLG_FILTERSPEC, *}},
};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let (kind, folder) = (args[1].as_str(), &args[2]);
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let dialog: IFileDialog = if kind == "save" {
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?
        } else {
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?
        };
        let options = dialog.GetOptions()?;
        match kind {
            "folder" => dialog.SetOptions(options | FOS_PICKFOLDERS)?,
            "multi" => dialog.SetOptions(options | FOS_ALLOWMULTISELECT)?,
            _ => {}
        }
        if kind != "folder" {
            let spec = |name, pattern| COMDLG_FILTERSPEC { pszName: name, pszSpec: pattern };
            dialog.SetFileTypes(&[spec(w!("Text files (*.txt)"), w!("*.txt")), spec(w!("Pictures (*.png)"), w!("*.png")), spec(w!("All files"), w!("*.*"))])?;
        }
        if kind == "save" {
            dialog.SetDefaultExtension(w!("txt"))?;
        }
        if let Some(name) = args.get(3) {
            dialog.SetFileName(&HSTRING::from(name.as_str()))?;
        }
        dialog.SetTitle(w!("arke-picker test"))?;
        let start: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(folder.as_str()), None)?;
        dialog.SetFolder(&start)?;
        if dialog.Show(None).is_err() {
            println!("cancelled");
            return Ok(());
        }
        let path = |item: IShellItem| -> Result<String> { Ok(item.GetDisplayName(SIGDN_FILESYSPATH)?.to_string().unwrap_or_default()) };
        if kind == "multi" {
            let results = dialog.cast::<IFileOpenDialog>()?.GetResults()?;
            for i in 0..results.GetCount()? {
                println!("ACCEPTED {}", path(results.GetItemAt(i)?)?);
            }
        } else {
            println!("ACCEPTED {}", path(dialog.GetResult()?)?);
        }
    }
    Ok(())
}
