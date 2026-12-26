use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use gpui::{App, Entity};
use language::DiagnosticSourceKind;
use lsp::{
    Diagnostic, DiagnosticSeverity, LanguageServerId, Position, PublishDiagnosticsParams, Range,
    Uri,
};
use project::{Project, lsp_store::DocumentDiagnosticsUpdate};
use underleaf::build::{Finding, Kind};
use util::ResultExt as _;

const SOURCE: &str = "latexmk";

pub struct Panel {
    server: LanguageServerId,
    files: BTreeSet<PathBuf>,
}

impl Panel {
    pub fn new(project: &Entity<Project>, cx: &App) -> Self {
        Self {
            server: project.read(cx).languages().next_language_server_id(),
            files: BTreeSet::new(),
        }
    }

    pub fn publish(&mut self, project: &Entity<Project>, findings: &[Finding], cx: &mut App) {
        let mut files: BTreeMap<PathBuf, Vec<Diagnostic>> = std::mem::take(&mut self.files)
            .into_iter()
            .map(|file| (file, Vec::new()))
            .collect();
        for finding in findings {
            files
                .entry(finding.file.clone())
                .or_default()
                .push(diagnostic(finding));
        }
        self.files = files
            .iter()
            .filter(|(_, diagnostics)| !diagnostics.is_empty())
            .map(|(file, _)| file.clone())
            .collect();
        let updates = files
            .into_iter()
            .filter_map(|(file, diagnostics)| {
                Some(DocumentDiagnosticsUpdate {
                    diagnostics: PublishDiagnosticsParams {
                        uri: Uri::from_file_path(file).ok()?,
                        diagnostics,
                        version: None,
                    },
                    result_id: None,
                    registration_id: None,
                    server_id: self.server,
                    disk_based_sources: vec![SOURCE.to_string()].into(),
                })
            })
            .collect();
        project
            .read(cx)
            .lsp_store()
            .update(cx, |store, cx| {
                store.merge_lsp_diagnostics(
                    DiagnosticSourceKind::Pushed,
                    updates,
                    |_, _, _| false,
                    cx,
                )
            })
            .log_err();
    }
}

fn diagnostic(finding: &Finding) -> Diagnostic {
    let line = finding.line.saturating_sub(1);
    let severity = match finding.kind {
        Kind::Error | Kind::Unbalanced => DiagnosticSeverity::ERROR,
        Kind::Reference | Kind::Citation | Kind::Label => DiagnosticSeverity::WARNING,
    };
    Diagnostic {
        range: Range::new(
            Position::new(line, finding.start),
            Position::new(line, finding.end),
        ),
        severity: Some(severity),
        source: Some(SOURCE.into()),
        message: finding.message.clone().into(),
        ..Default::default()
    }
}
