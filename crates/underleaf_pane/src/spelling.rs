use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, bail};
use gpui::{App, AsyncApp};
use language::{LspAdapter, LspAdapterDelegate, LspInstaller, Toolchain};
use lsp::{LanguageServerBinary, LanguageServerName};
use workspace::AppState;

pub const NAME: &str = "underleaf-spell";

/// The spell check of `underleaf spell`, which is a language server beside the binary of the editor.
struct Spelling;

pub fn init(cx: &mut App) {
    if let Some(state) = AppState::try_global(cx) {
        state.languages.register_lsp_adapter("LaTeX".into(), Arc::new(Spelling));
    }
}

pub fn server_beside(editor: &Path) -> Option<LanguageServerBinary> {
    let path = editor.with_file_name("underleaf");
    path.is_file().then(|| LanguageServerBinary {
        path,
        arguments: vec!["spell".into()],
        env: None,
    })
}

impl LspAdapter for Spelling {
    fn name(&self) -> LanguageServerName {
        LanguageServerName::new_static(NAME)
    }
}

impl LspInstaller for Spelling {
    type BinaryVersion = ();

    async fn check_if_user_installed(
        &self,
        _: &Arc<dyn LspAdapterDelegate>,
        _: Option<Toolchain>,
        _: &AsyncApp,
    ) -> Option<LanguageServerBinary> {
        server_beside(&std::env::current_exe().ok()?)
    }

    async fn fetch_latest_server_version(
        &self,
        _: &Arc<dyn LspAdapterDelegate>,
        _: bool,
        _: &mut AsyncApp,
    ) -> Result<()> {
        bail!("underleaf was not found beside the editor")
    }

    fn fetch_server_binary(
        &self,
        _: (),
        _: PathBuf,
        _: &Arc<dyn LspAdapterDelegate>,
        _: AsyncApp,
    ) -> impl Future<Output = Result<LanguageServerBinary>> + use<> {
        async { bail!("underleaf was not found beside the editor") }
    }

    async fn cached_server_binary(
        &self,
        _: PathBuf,
        _: &dyn LspAdapterDelegate,
        _: AsyncApp,
    ) -> Option<LanguageServerBinary> {
        None
    }
}
