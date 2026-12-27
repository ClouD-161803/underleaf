use std::path::PathBuf;

use anyhow::{Context as _, Result};
use db::{
    kvp::KeyValueStore,
    query,
    sqlez::{domain::Domain, thread_safe_connection::ThreadSafeConnection},
    sqlez_macros::sql,
};
use gpui::{App, AppContext as _, Context, Entity, Task, TaskExt as _, WeakEntity, Window};
use project::Project;
use underleaf::{
    build,
    view::{Mode, Place},
};
use util::ResultExt as _;
use workspace::{
    ItemId, Workspace, WorkspaceDb, WorkspaceId, delete_unloaded_items, item::SerializableItem,
};

use crate::{
    paper::{Key, Paper},
    pdf_view::{PdfView, PdfViewEvent},
};

pub struct PdfViewDb(ThreadSafeConnection);

impl Domain for PdfViewDb {
    const NAME: &str = stringify!(PdfViewDb);

    const MIGRATIONS: &[&str] = &[sql!(
        CREATE TABLE underleaf_pdfs (
            workspace_id INTEGER,
            item_id INTEGER,
            root BLOB,
            place TEXT,
            PRIMARY KEY(workspace_id, item_id),
            FOREIGN KEY(workspace_id) REFERENCES workspaces(workspace_id)
            ON DELETE CASCADE
        ) STRICT;
    )];
}

db::static_connection!(PdfViewDb, [WorkspaceDb]);

impl PdfViewDb {
    query! {
        async fn save(item_id: ItemId, workspace_id: WorkspaceId, root: PathBuf, place: String) -> Result<()> {
            INSERT OR REPLACE INTO underleaf_pdfs(item_id, workspace_id, root, place)
            VALUES (?, ?, ?, ?)
        }
    }

    query! {
        fn find(item_id: ItemId, workspace_id: WorkspaceId) -> Result<Option<(PathBuf, String)>> {
            SELECT root, place
            FROM underleaf_pdfs
            WHERE item_id = ? AND workspace_id = ?
        }
    }
}

pub fn read_place(text: &str) -> Option<Place> {
    let (page, x, y, zoom, mode) = serde_json::from_str(text).ok()?;
    let mode = match Mode::from_u8(mode) {
        Mode::Free => Mode::FitText,
        mode => mode,
    };
    Some(Place {
        page,
        x,
        y,
        zoom,
        mode,
    })
}

pub fn write_place(place: Place) -> Option<String> {
    let place = (place.page, place.x, place.y, place.zoom, place.mode.to_u8());
    serde_json::to_string(&place).ok()
}

fn place_key((root, figure): &Key) -> String {
    let path = figure.as_ref().unwrap_or(root);
    format!("underleaf-place:{}", path.display())
}

pub fn last_place(key: &Key, cx: &App) -> Option<Place> {
    let place = KeyValueStore::global(cx).read_kvp(&place_key(key));
    read_place(&place.log_err().flatten()?)
}

pub fn keep_place(key: &Key, place: Place, cx: &App) -> Task<()> {
    let Some(place) = write_place(place) else {
        return Task::ready(());
    };
    let key = place_key(key);
    let store = KeyValueStore::global(cx);
    cx.background_spawn(async move {
        store.write_kvp(key, place).await.log_err();
    })
}

impl SerializableItem for PdfView {
    fn serialized_item_kind() -> &'static str {
        "UnderleafPdf"
    }

    fn cleanup(
        workspace_id: WorkspaceId,
        alive_items: Vec<ItemId>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let db = PdfViewDb::global(cx);
        delete_unloaded_items(alive_items, workspace_id, "underleaf_pdfs", &db, cx)
    }

    fn deserialize(
        project: Entity<Project>,
        workspace: WeakEntity<Workspace>,
        workspace_id: WorkspaceId,
        item_id: ItemId,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Entity<Self>>> {
        let db = PdfViewDb::global(cx);
        window.spawn(cx, async move |cx| {
            let (root, place) = db
                .find(item_id, workspace_id)?
                .context("the PDF is not in the database")?;
            let place = read_place(&place);
            cx.update(|window, cx| {
                let paper = Paper::open(build::paper(&root), cx);
                let project = project.downgrade();
                cx.new(|cx| PdfView::new(paper, place, project, workspace, window, cx))
            })
        })
    }

    fn serialize(
        &mut self,
        workspace: &mut Workspace,
        item_id: ItemId,
        _: bool,
        cx: &mut Context<Self>,
    ) -> Option<Task<Result<()>>> {
        let workspace_id = workspace.database_id()?;
        let root = self.paper().read(cx).root().to_path_buf();
        let place = write_place(self.place())?;
        let db = PdfViewDb::global(cx);
        Some(cx.background_spawn(async move { db.save(item_id, workspace_id, root, place).await }))
    }

    fn should_serialize(&self, event: &Self::Event) -> bool {
        matches!(
            event,
            PdfViewEvent::TitleChanged | PdfViewEvent::PlaceChanged
        )
    }
}
