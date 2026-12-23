//! IPC tests of the desktop commands on Tauri's mock runtime (VFS-1 X1): the
//! frontend's exact `invoke` payloads go through the real command handler and managed state.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::MockRuntime;
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};
use tauri::webview::InvokeRequest;
use tauri::{App, Manager, WebviewWindow, WebviewWindowBuilder};
use vfs_core::Error;
use vfs_desktop_lib::i18n::{self, Lang};
use vfs_desktop_lib::{commands, init_core, open_core, AppState, INDEX_FILE};

fn mock_app() -> (App<MockRuntime>, WebviewWindow<MockRuntime>) {
    let app = mock_builder()
        .invoke_handler(commands::handler())
        .build(mock_context(noop_assets()))
        .expect("mock app");
    let webview = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .expect("mock webview");
    (app, webview)
}

/// Origin of the bundled frontend; only a local origin may call app commands.
#[cfg(windows)]
const APP_ORIGIN: &str = "http://tauri.localhost";
#[cfg(not(windows))]
const APP_ORIGIN: &str = "tauri://localhost";

/// Sends `cmd` with `args` as the frontend's `invoke(cmd, args)` would; `Err` is the
/// rejection value (`ApiError`).
fn invoke(webview: &WebviewWindow<MockRuntime>, cmd: &str, args: Value) -> Result<Value, Value> {
    get_ipc_response(
        webview,
        InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: APP_ORIGIN.parse().unwrap(),
            body: InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        },
    )
    .map(|body| body.deserialize::<Value>().expect("json response"))
}

/// VFS-1 AC-5: the progress command answers through IPC with the contract's camelCase
/// shape, and failures reject with an `ApiError` code.
#[test]
fn progress_and_errors_over_ipc() {
    let data = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    let vfs = vfs_core::Vfs::open(&data.path().join(INDEX_FILE)).unwrap();
    app.manage(AppState::open(vfs));

    let progress = invoke(&webview, "get_progress", json!({})).unwrap();
    assert_eq!(progress["state"], json!("idle"));
    assert_eq!(progress["filesIndexed"], json!(0));

    let err = invoke(&webview, "rescan", json!({ "id": null })).unwrap_err();
    assert_eq!(err["code"], json!(Error::Unavailable(String::new()).code()));

    let err = invoke(&webview, "reveal", json!({ "id": 999, "isDir": false })).unwrap_err();
    assert_eq!(err["code"], json!(Error::NotFound(String::new()).code()));
}

/// VFS-22 R2: the UI reads the OS locale through `system_locale`, a string (empty when the
/// OS does not say), with no index needed.
#[test]
fn system_locale_over_ipc() {
    let (_app, webview) = mock_app();
    let locale = invoke(&webview, "system_locale", json!({})).unwrap();
    assert!(locale.is_string(), "{locale}");
}

/// VFS-22 R5: the UI hands its language to the shell, which answers with nothing and ignores
/// a code that is not a language. Off macOS a real language is applied too; on macOS that
/// builds the app menu, which AppKit allows only on the main thread the mock runtime lacks.
#[test]
fn set_language_over_ipc() {
    let (_app, webview) = mock_app();
    let langs: &[&str] = if cfg!(target_os = "macos") {
        &["fr"]
    } else {
        &["en", "es", "fr"]
    };
    for lang in langs {
        let reply = invoke(&webview, "set_language", json!({ "lang": lang })).unwrap();
        assert!(reply.is_null(), "{lang}: {reply}");
    }
}

/// Every non-empty label of the app menu built in `lang`: submenus and their items.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn menu_labels(app: &App<MockRuntime>, lang: Lang) -> Vec<String> {
    let menu = i18n::menu(app.handle(), lang).expect("menu");
    let mut out = Vec::new();
    for kind in menu.items().unwrap() {
        let sub = kind.as_submenu().expect("top level is submenus");
        out.push(sub.text().unwrap());
        for item in sub.items().unwrap() {
            if let Some(p) = item.as_predefined_menuitem() {
                out.push(p.text().unwrap());
            }
        }
    }
    out.retain(|l| !l.is_empty());
    out
}

/// VFS-22 AC-6: the app menu is built in the language asked for: its submenus and items carry
/// that language's words, with the product name filled in. Off macOS only: AppKit builds menus
/// only on the main thread, which the mock runtime lacks.
#[cfg(not(target_os = "macos"))]
#[test]
fn menu_is_built_in_the_language() {
    let (app, _webview) = mock_app();
    let name = app.package_info().name.clone();
    for lang in [Lang::Es, Lang::En] {
        let m = &lang.strings().menu;
        let labels = menu_labels(&app, lang);
        for want in [m.edit, m.view, m.window, m.copy, m.paste, m.close_window] {
            assert!(
                labels.iter().any(|l| l == want),
                "{lang:?}: {want} in {labels:?}"
            );
        }
        let quit = m.quit.replace("{app}", &name);
        assert!(labels.contains(&quit), "{lang:?}: {quit} in {labels:?}");
        assert!(labels.iter().all(|l| !l.contains("{app}")), "{labels:?}");
    }
    assert_ne!(menu_labels(&app, Lang::Es), menu_labels(&app, Lang::En));
}

fn write_file(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"x").unwrap();
}

/// VFS-1 AC-4 + AC-5 + AC-10 (X1): add_root -> search -> get_progress end to end
/// over IPC, with the real indexer thread on a temporary tree; VFS-13 AC-7: `suggest` too.
#[test]
fn add_root_search_progress_end_to_end() {
    let data = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tree.path()).unwrap();
    write_file(
        &root
            .join("Gestoría")
            .join("Año 2019")
            .join("Notaría Pérez escritura.pdf"),
    );
    write_file(&root.join("Fotos").join("IMG_0001.jpg"));
    std::fs::create_dir_all(root.join("Vacía")).unwrap();

    let (app, webview) = mock_app();
    init_core(app.handle(), &data.path().join("app").join(INDEX_FILE)).expect("init core");

    let added = invoke(
        &webview,
        "add_root",
        json!({ "path": root.to_string_lossy() }),
    )
    .expect("add_root");
    assert_eq!(added["path"], json!(root.to_string_lossy()));
    assert_eq!(
        added["drive"],
        json!("local"),
        "a temp folder is on the system disk"
    );
    let root_id = added["id"].as_i64().unwrap();

    let roots = invoke(&webview, "list_roots", json!({})).unwrap();
    assert_eq!(roots.as_array().unwrap().len(), 1);

    let query = json!({ "query": { "text": "notaria", "filters": { "kinds": ["document"] } } });
    let deadline = Instant::now() + Duration::from_secs(30);
    let hit = loop {
        let res = invoke(&webview, "search", query.clone()).expect("search");
        if let Some(hit) = res["hits"].as_array().and_then(|h| h.first()).cloned() {
            break hit;
        }
        assert!(
            Instant::now() < deadline,
            "file not indexed within 30 s: {res}"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(hit["name"], json!("Notaría Pérez escritura.pdf"));
    assert_eq!(hit["kind"], json!("document"));
    assert_eq!(hit["isDir"], json!(false));
    assert!(hit["dir"].as_str().unwrap().ends_with("Año 2019"));

    // VFS-38 R14: `scope` travels in the query of `search` and `suggest`. Under names only,
    // `gestoria notaria` finds nothing (the words are only together in the path), and the
    // suggestion drops the scope with the «Todo» count.
    let names = json!({ "query": { "text": "gestoria notaria", "scope": "names" } });
    let res = invoke(&webview, "search", names.clone()).expect("search");
    assert_eq!(res["total"], json!(0), "{res}");
    let all = json!({ "query": { "text": "gestoria notaria", "scope": "all" } });
    let res = invoke(&webview, "search", all).expect("search");
    assert_eq!(res["hits"][0]["name"], json!("Notaría Pérez escritura.pdf"));
    let s = invoke(&webview, "suggest", names).expect("suggest");
    assert_eq!(s["kind"], json!("dropFilters"));
    assert_eq!(s["count"], json!(1));

    // VFS-13 AC-7: `suggest` answers a search with no hits with the contract's shape, or null.
    let photos = json!({ "query": { "text": "notaria", "filters": { "kinds": ["photo"] } } });
    let s = invoke(&webview, "suggest", photos).expect("suggest");
    assert_eq!(s["kind"], json!("dropFilters"));
    assert_eq!(s["clearFilters"], json!(true));
    assert_eq!(s["text"], json!("notaria"));
    assert_eq!(s["count"], json!(1));
    assert_eq!(s["capped"], json!(false));
    let hopeless = json!({ "query": { "text": "zqxw", "filters": {} } });
    assert_eq!(
        invoke(&webview, "suggest", hopeless).expect("suggest"),
        json!(null)
    );

    let progress = invoke(&webview, "get_progress", json!({})).unwrap();
    assert!(["idle", "scanning", "paused"].contains(&progress["state"].as_str().unwrap()));
    let roots = progress["roots"].as_array().unwrap();
    assert!(roots.iter().any(|r| r["rootId"] == json!(root_id)));

    invoke(&webview, "set_paused", json!({ "paused": true })).unwrap();
    invoke(&webview, "set_paused", json!({ "paused": false })).unwrap();
    // VFS-32 R1, R8: `set_root_paused` over IPC; the root list carries `paused`.
    let paused = |on: bool| {
        invoke(
            &webview,
            "set_root_paused",
            json!({ "id": root_id, "paused": on }),
        )
        .unwrap();
        let roots = invoke(&webview, "list_roots", json!({})).unwrap();
        assert_eq!(roots[0]["paused"], json!(on));
    };
    paused(true);
    paused(false);
    invoke(&webview, "remove_root", json!({ "id": root_id })).unwrap();

    app.state::<AppState>().vfs().unwrap().shutdown();
}

/// VFS-6 AC-8, AC-11, AC-12 over IPC: with the setting off `search_sources` returns files only
/// and the status says so; once on and read, `["bookmarks"]` returns bookmark results with
/// the contract's shape; `open_bookmark` refuses an unknown id and a non-web address.
/// VFS-44 AC-1: `set_bookmarks_enabled` takes the browser whose switch it turns.
#[test]
fn bookmark_commands_over_ipc() {
    use rusqlite::Connection;
    use std::sync::Arc;
    use vfs_bookmarks::testing::{FakeFirefox, Places, MENU};
    use vfs_bookmarks::Bookmarks;
    use vfs_desktop_lib::bookmarks::BookmarkState;

    let data = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    let index = data.path().join(INDEX_FILE);
    let vfs = vfs_core::Vfs::open(&index).unwrap();
    let root = data.path().join("datos");
    write_file(&root.join("Recetas.pdf"));
    vfs.add_root(&root).unwrap();
    vfs.scan_to_completion(&std::sync::atomic::AtomicBool::new(false))
        .unwrap();
    app.manage(AppState::open(vfs));

    let mut ff = FakeFirefox::new(&data.path().join("Firefox"));
    let profile = ff.add_profile("default", "p.default");
    {
        let conn = Connection::open(profile.join("places.sqlite")).unwrap();
        let p = Places { conn: &conn };
        p.bookmark(MENU, Some("Recetas de la abuela"), "https://r.es/", 10);
        p.bookmark(MENU, Some("Recetas locales"), "file:///r.pdf", 10);
    }
    let bm =
        Arc::new(Bookmarks::open(&vfs_bookmarks::bookmarks_db_path(&index), ff.locator()).unwrap());
    app.manage(BookmarkState::new(Arc::clone(&bm)));

    let query = json!({ "text": "recetas", "filters": {}, "limit": 50, "offset": 0 });
    let st = invoke(&webview, "get_bookmarks_status", json!({})).unwrap();
    assert_eq!(
        (st["enabled"].clone(), st["state"].clone()),
        (json!(false), json!("never"))
    );
    let r = invoke(
        &webview,
        "search_sources",
        json!({ "query": query, "options": { "sources": [] } }),
    )
    .unwrap();
    let hits = r["hits"].as_array().unwrap();
    assert!(!hits.is_empty());
    assert!(hits.iter().all(|h| h["source"] == json!("files")));

    let st = invoke(
        &webview,
        "set_bookmarks_enabled",
        json!({ "enabled": true }),
    )
    .unwrap();
    assert_eq!(st["enabled"], json!(true));
    bm.refresh().unwrap();
    let r = invoke(
        &webview,
        "search_sources",
        json!({ "query": query, "options": { "sources": ["bookmarks"], "sort": "relevance" } }),
    )
    .unwrap();
    let hits = r["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|h| h["isFolder"] == json!(false)));
    let web = hits.iter().find(|h| h["openable"] == json!(true)).unwrap();
    assert_eq!(web["source"], json!("bookmarks"));
    assert_eq!(web["root"], json!("menu"));
    assert_eq!(web["url"], json!("https://r.es/"));
    assert_eq!(web["browser"], json!("firefox"));
    assert_eq!(web["alsoIn"], json!([]));
    assert!(web["folder"].as_array().unwrap().is_empty());
    let local = hits.iter().find(|h| h["openable"] == json!(false)).unwrap();
    let err = invoke(&webview, "open_bookmark", json!({ "id": local["id"] })).unwrap_err();
    assert_eq!(err["code"], json!(Error::Unavailable(String::new()).code()));
    let err = invoke(&webview, "open_bookmark", json!({ "id": 987654 })).unwrap_err();
    assert_eq!(err["code"], json!(Error::NotFound(String::new()).code()));

    let st = invoke(
        &webview,
        "set_bookmarks_enabled",
        json!({ "enabled": true, "browser": "chrome" }),
    )
    .unwrap();
    let chrome = st["browsers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["browser"] == json!("chrome"))
        .unwrap()
        .clone();
    assert_eq!(chrome["enabled"], json!(true));
    let st = invoke(
        &webview,
        "set_bookmarks_enabled",
        json!({ "enabled": false, "browser": "chrome" }),
    )
    .unwrap();
    assert_eq!(st["count"], json!(2));

    let st = invoke(
        &webview,
        "set_bookmarks_enabled",
        json!({ "enabled": false }),
    )
    .unwrap();
    assert_eq!(st["count"], json!(0));
}

/// VFS-21 AC-3 + AC-4: the update setting round-trips over IPC, and with it off the check
/// answers "no update" without building an updater (the mock app has no updater plugin, so
/// building one would fail the call).
#[test]
fn update_check_off_makes_no_connection() {
    use vfs_desktop_lib::updates::UpdateState;
    let data = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    app.manage(UpdateState::new(data.path()));

    let settings = invoke(&webview, "get_update_settings", json!({})).unwrap();
    assert_eq!(settings, json!({ "checkOnOpen": true }));

    let settings = invoke(&webview, "set_update_check", json!({ "enabled": false })).unwrap();
    assert_eq!(settings, json!({ "checkOnOpen": false }));
    let settings = invoke(&webview, "get_update_settings", json!({})).unwrap();
    assert_eq!(settings, json!({ "checkOnOpen": false }));

    assert_eq!(
        invoke(&webview, "check_for_update", json!({})).unwrap(),
        Value::Null
    );

    let err = invoke(&webview, "install_update", json!({})).unwrap_err();
    assert_eq!(err["code"], json!(Error::NotFound(String::new()).code()));
}

/// VFS-20 AC-7, VFS-48 AC-1, AC-2: "Ver el informe" answers over IPC with the frontend's
/// payload (the text only), and never carries the root path, even when the text names it.
#[test]
fn feedback_report_over_ipc() {
    let data = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    let vfs = vfs_core::Vfs::open(&data.path().join(INDEX_FILE)).unwrap();
    let root = vfs.add_root(tree.path()).unwrap();
    app.manage(AppState::open(vfs));

    let description = format!("Va lento en {}", root.path);
    let text = invoke(
        &webview,
        "feedback_report",
        json!({ "description": description }),
    )
    .unwrap();
    let text = text.as_str().unwrap();
    assert!(text.starts_with("VFS diagnostic report"), "{text}");
    assert!(text.contains("Va lento en <ruta>"), "{text}");
    assert!(
        text.contains(&format!("root {}: drive=", root.id)),
        "{text}"
    );
    assert!(!text.contains(&root.path), "{text}");
}

/// Polls `content_status` until `f` holds, for at most 60 s.
fn content_status_until(webview: &WebviewWindow<MockRuntime>, f: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let st = invoke(webview, "content_status", json!({})).expect("content_status");
        if f(&st) {
            return st;
        }
        assert!(Instant::now() < deadline, "content status: {st}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// VFS-29 AC-10, AC-11 (R11, D15): with search by meaning on and a complete vector set, the
/// app's content searches and chats get a searcher with the ranker. With no worker able to
/// start here, the ranker cannot answer, so the «Documentos» answer says meaning was
/// unavailable (with it off it says off): the fused path is the one taken.
#[test]
fn content_searches_use_the_ranker_when_meaning_is_on() {
    use vfs_desktop_lib::content::ContentRuns;
    use vfs_desktop_lib::meaning::{MeaningRuns, RELEASES};
    let data = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    app.manage(ContentRuns::default());
    app.manage(MeaningRuns::default());
    let db = data.path().join("app").join(INDEX_FILE);
    let dir = db.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&dir).unwrap();
    // A content store and a complete vector set, as earlier runs left them.
    vfs_content::testing::write_doc(&db, 1, "Factura de la clínica dental.").unwrap();
    {
        let mut store = vfs_semantic::store::Store::open(&db).unwrap();
        let set = store.set_id(&vfs_semantic::LOCAL_MODEL).unwrap();
        let v = vec![1.0f32 / (384f32).sqrt(); 384];
        store
            .insert(set, &[(vfs_semantic::store::text_hash("x"), v)])
            .unwrap();
        store.set_complete(set, true).unwrap();
    }
    // The model "installed" (files present, marker written), so nothing is downloaded.
    let version = app.package_info().version.to_string();
    let downloads = vfs_semantic::install::downloads(
        &vfs_semantic::LOCAL_MODEL,
        &format!("{RELEASES}/v{version}/"),
        "",
    );
    let models = vfs_semantic::service::model_dir(&dir, &vfs_semantic::LOCAL_MODEL);
    std::fs::create_dir_all(&models).unwrap();
    for d in &downloads {
        std::fs::write(models.join(&d.file), b"not a real file").unwrap();
    }
    let urls: Vec<&str> = downloads.iter().map(|d| d.url.as_str()).collect();
    std::fs::write(
        models.join("installed.json"),
        serde_json::to_string(&urls).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join(vfs_semantic::service::SETTINGS_FILE),
        // Paused: a run would drop these vectors, whose document is in no chosen folder.
        r#"{"enabled":true,"paused":true}"#,
    )
    .unwrap();

    // With no folder chosen for it, meaning would not serve (VFS-63 R3).
    let scope = vfs_content::ai_scope::AiScope {
        include: vec![dir.to_string_lossy().into_owned()],
        ..Default::default()
    };
    vfs_content::ai_scope::save(&dir, &scope).unwrap();

    init_core(app.handle(), &db).expect("init core");
    let st = invoke(&webview, "meaning_status", json!({})).unwrap();
    assert_eq!(st["searchable"], json!(true), "{st}");
    let res = invoke(
        &webview,
        "content_search",
        json!({ "query": "gastos médicos", "filters": {}, "offset": 0 }),
    )
    .unwrap();
    assert_eq!(res["meaning"], json!("unavailable"), "{res}");
    // A chat's searcher is the same one (D15).
    let s = vfs_desktop_lib::meaning::searcher(app.handle(), &db).unwrap();
    assert!(s.has_meaning());

    // Switched off, searches are BM25 alone and say so.
    invoke(&webview, "meaning_set_enabled", json!({ "on": false })).unwrap();
    let res = invoke(
        &webview,
        "content_search",
        json!({ "query": "gastos médicos", "filters": {}, "offset": 0 }),
    )
    .unwrap();
    assert_eq!(res["meaning"], json!("off"), "{res}");
    assert!(!vfs_desktop_lib::meaning::searcher(app.handle(), &db)
        .unwrap()
        .has_meaning());
}

/// VFS-29 AC-1 (R1, R1a, R15): search by meaning over IPC. Off by default: its status says off,
/// pausing writes nothing, warming does nothing, and no model folder or vector store exists;
/// the offer gives the download size and the memory before anything is downloaded; turning it
/// on while content search is off is refused.
#[test]
fn meaning_commands_over_ipc() {
    use vfs_desktop_lib::content::ContentRuns;
    use vfs_desktop_lib::meaning::MeaningRuns;
    let data = tempfile::tempdir().unwrap();
    let (app, webview) = mock_app();
    app.manage(ContentRuns::default());
    app.manage(MeaningRuns::default());
    let db = data.path().join("app").join(INDEX_FILE);
    init_core(app.handle(), &db).expect("init core");
    let dir = db.parent().unwrap();

    let st = invoke(&webview, "meaning_status", json!({})).unwrap();
    assert_eq!(st["phase"]["kind"], json!("off"));
    assert_eq!(st["settings"]["enabled"], json!(false));
    assert_eq!(st["searchable"], json!(false));
    invoke(&webview, "meaning_set_paused", json!({ "paused": true })).unwrap();
    invoke(&webview, "meaning_warm", json!({})).unwrap();
    let offer = invoke(&webview, "meaning_offer", json!({})).unwrap();
    assert!(
        offer["downloadBytes"].as_u64().unwrap() > 100_000_000,
        "{offer}"
    );
    assert!(offer["ramBytes"].as_u64().unwrap() > 0, "{offer}");
    assert_eq!(offer["chunks"], json!(0), "content search is off");
    // VFS-69 AC-2, AC-3: the precise model is offered only with a card, and choosing one
    // needs search by meaning on.
    let precise = json!({ "model": vfs_semantic::PRECISE_MODEL.name });
    let card = invoke(&webview, "meaning_graphics", json!({})).unwrap() == json!("usable");
    let asked = invoke(&webview, "meaning_offer", precise.clone());
    assert_eq!(asked.is_ok(), card, "{asked:?}");
    assert!(asked.is_err() || asked.unwrap()["freeRamBytes"].as_u64() > Some(0));
    assert!(invoke(&webview, "meaning_set_model", precise).is_err());
    let refused = invoke(&webview, "meaning_set_enabled", json!({ "on": true }));
    assert!(refused.is_err(), "{refused:?}");
    let st = invoke(&webview, "meaning_status", json!({})).unwrap();
    assert_eq!(st["settings"]["enabled"], json!(false));
    assert!(
        !dir.join("meaning.json").exists(),
        "nothing written while off"
    );
    assert!(!dir.join("models").exists());
    assert!(!dir.join("vectors.db").exists());
}

/// VFS-27 AC-2, AC-4, AC-5, AC-14 over IPC: the content commands with their exact payloads and
/// camelCase shapes. Off by default, nothing has a reason and search reports off; switched
/// on with no worker next to the test binary, the run stops with the worker reason and no
/// document changes state; the offer counts documents and the counts carry the store size;
/// «Borrar lo leído» removes the store and switches off.
#[test]
fn content_commands_over_ipc() {
    use vfs_desktop_lib::content::ContentRuns;
    let data = tempfile::tempdir().unwrap();
    let tree = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(tree.path()).unwrap();
    write_file(&root.join("Cartas").join("carta.txt"));

    let (app, webview) = mock_app();
    app.manage(ContentRuns::default());
    let db = data.path().join("app").join(INDEX_FILE);
    init_core(app.handle(), &db).expect("init core");
    invoke(
        &webview,
        "add_root",
        json!({ "path": root.to_string_lossy() }),
    )
    .expect("add_root");

    // Off by default (AC-2).
    let st = content_status_until(&webview, |st| st["phase"]["kind"] == json!("off"));
    assert_eq!(st["settings"]["enabled"], json!(false));
    assert!(
        st.get("done").is_some() && st.get("perHour").is_some(),
        "{st}"
    );
    // The offer's numbers (AC-4), read from the name index alone, once the folder's name
    // scan has found its one document.
    let deadline = Instant::now() + Duration::from_secs(60);
    let offer = loop {
        let offer = invoke(&webview, "content_offer", json!({})).unwrap();
        if offer["documents"] == json!(1) {
            break offer;
        }
        assert!(Instant::now() < deadline, "offer: {offer}");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        offer["seconds"].is_array() && offer["bytes"].is_array(),
        "{offer}"
    );
    assert!(offer["lowSpace"].is_boolean(), "{offer}");
    // «Ahora no» (AC-4): offered, still off.
    let not_now = invoke(&webview, "content_mark_offered", json!({})).unwrap();
    assert_eq!(not_now["settings"]["offered"], json!(true));
    assert_eq!(not_now["settings"]["enabled"], json!(false));
    // VFS-56 AC-3 (R6): «Qué tipos lee» comes from the AI's type groups.
    let groups = invoke(&webview, "content_type_groups", json!({})).unwrap();
    assert_eq!(groups, json!(vfs_content::ai_scope::TYPE_GROUPS));
    let unread = invoke(&webview, "content_unread", json!({ "fileIds": [1, 2] })).unwrap();
    assert_eq!(unread, json!([[1, null], [2, null]]));
    let off = invoke(
        &webview,
        "content_search",
        json!({ "query": "carta", "filters": {}, "offset": 0 }),
    );
    assert!(off.is_err(), "{off:?}");

    // On, with no worker beside the test binary: a run-level reason (AC-14).
    let on = invoke(&webview, "content_set_enabled", json!({ "on": true })).unwrap();
    assert_eq!(on["settings"]["enabled"], json!(true));
    let stopped = content_status_until(&webview, |st| st["phase"]["kind"] == json!("stopped"));
    assert_eq!(
        stopped["phase"]["reason"],
        json!("worker_cannot_start"),
        "{stopped}"
    );
    let counts = invoke(&webview, "content_unread_counts", json!({})).unwrap();
    assert_eq!(counts["byReason"], json!([]));
    let pending = stopped["total"].as_u64().unwrap() - stopped["done"].as_u64().unwrap();
    assert_eq!(counts["pending"], json!(pending));
    assert!(counts["storeBytes"].as_u64().unwrap() > 0, "{counts}");
    let page = invoke(
        &webview,
        "content_search",
        json!({ "query": "carta", "filters": {}, "offset": 20 }),
    )
    .unwrap();
    assert_eq!(page["hits"], json!([]));
    assert_eq!(page["partial"], json!(false));
    let retried = invoke(&webview, "content_retry", json!({})).unwrap();
    assert_eq!(retried["settings"]["enabled"], json!(true));

    // «Borrar lo leído de los documentos» (AC-5): name search is not touched.
    let names = json!({ "query": { "text": "carta", "filters": {} } });
    let before = invoke(&webview, "search", names.clone()).unwrap()["hits"].clone();
    assert!(!before.as_array().unwrap().is_empty(), "{before}");
    let deleted = invoke(&webview, "content_delete_store", json!({})).unwrap();
    let after = invoke(&webview, "search", names).unwrap()["hits"].clone();
    assert_eq!(after, before, "name search returns the same hits");
    assert_eq!(deleted["settings"]["enabled"], json!(false));
    assert_eq!(deleted["phase"]["kind"], json!("off"));
    let gone = invoke(
        &webview,
        "content_search",
        json!({ "query": "carta", "filters": {}, "offset": 0 }),
    );
    assert!(gone.is_err(), "the store is gone: {gone:?}");
}

/// VFS-39 AC-1, AC-2: the index opens on its own thread. While the open is held up (here
/// by another connection's write lock; in the field by a `quick_check` of a multi-GB index
/// after an unclean exit), `open_core` has already returned, so the main thread runs the
/// event loop and the window paints; index commands reject with `unavailable` instead of
/// hanging, and `wait_core` resolves once the index is open, after which they work.
#[test]
fn index_opens_off_the_main_thread() {
    let data = tempfile::tempdir().unwrap();
    let db = data.path().join(INDEX_FILE);
    let holder = rusqlite::Connection::open(&db).unwrap();
    holder
        .execute_batch("PRAGMA journal_mode=WAL; BEGIN IMMEDIATE; CREATE TABLE hold(x);")
        .unwrap();
    let (app, webview) = mock_app();

    let started = Instant::now();
    open_core(app.handle(), db.clone()).unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "open_core waited for the open"
    );
    let err = invoke(&webview, "list_roots", json!({})).unwrap_err();
    assert_eq!(err["code"], json!(Error::Unavailable(String::new()).code()));

    const HELD: Duration = Duration::from_millis(800);
    let waited = std::thread::scope(|s| {
        let waiter = s.spawn(|| {
            let asked = Instant::now();
            invoke(&webview, "wait_core", json!({})).unwrap();
            asked.elapsed()
        });
        std::thread::sleep(HELD);
        holder.execute_batch("ROLLBACK").unwrap();
        waiter.join().unwrap()
    });
    assert!(
        waited >= HELD - Duration::from_millis(100),
        "resolved before the open: {waited:?}"
    );
    assert_eq!(
        invoke(&webview, "list_roots", json!({})).unwrap(),
        json!([])
    );

    app.state::<AppState>().vfs().unwrap().shutdown();
}
