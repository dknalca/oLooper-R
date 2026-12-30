use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSArray, NSString};
use std::path::PathBuf;

pub fn pick_files_and_folders(extensions: &[&str]) -> Option<Vec<PathBuf>> {
    let panel = NSOpenPanel::openPanel(MainThreadMarker::new()?);
    panel.setTitle(Some(&NSString::from_str("Importar archivos y carpetas")));
    panel.setCanChooseFiles(true);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(true);
    let types = NSArray::from_retained_slice(
        &extensions
            .iter()
            .map(|ext| NSString::from_str(ext))
            .collect::<Vec<_>>(),
    );
    // Extension filters also work for containers without a registered UTType.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&types));
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    Some(
        panel
            .URLs()
            .to_vec()
            .iter()
            .filter_map(|url| url.to_file_path())
            .collect(),
    )
}
