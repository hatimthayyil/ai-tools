//! A client and a server over a real socket: what is written is told again, by the routes of threads
//! and of the store.

use std::{fs, process::Command, slice, time::Duration};

use ai_server::{
    Snapshots,
    api::{
        BranchId, HarnessOperation, Item, ItemId, ListedThread, NameProject, NewSession, NewTurn,
        OnThread, Operation, OperationId, Portion, ProjectId, SegmentId, SessionId, ThreadId,
        ThreadOperation, TurnId,
    },
    client::{Client, Error},
    server,
};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(30);

#[test]
fn a_client_writes_and_reads_threads_and_has_them_exported() {
    let folder = TempDir::new().unwrap();
    let export = folder.path().join("export");
    let snapshots = Snapshots {
        folder: export.clone(),
        every: Duration::from_secs(24 * 60 * 60),
    };
    let server = server::start(
        folder.path(),
        "1.0.0",
        snapshots,
        ai_server::summaries::Setup::none(),
    )
    .unwrap();
    let client = Client::new(folder.path()).unwrap();

    let (thread, branch) = (ThreadId::new(), BranchId::new());
    let project = ProjectId::new();
    let (session, segment) = (SessionId::new(), SegmentId::new());
    let sent = Item {
        id: ItemId::new(),
        // More than a member of the export holds.
        content: format!("{{\"café\": 1 }}{}", "long ".repeat(300_000)),
    };
    let item = Item::from(sent.clone());
    let on = |operation| {
        Operation::Thread(ThreadOperation {
            id: OperationId::new(),
            thread,
            operation,
        })
    };
    let name = "main work".to_owned();
    let mut operations = vec![
        Operation::Harness(HarnessOperation::BeginSession(NewSession {
            id: session,
            harness: "claude".to_owned(),
            key: "key".to_owned(),
        })),
        Operation::Harness(HarnessOperation::BeginTurn(NewTurn {
            id: TurnId::new(),
            session,
            first_item: sent,
        })),
        on(OnThread::NewThread {
            name: "main".to_owned(),
            project,
        }),
        on(OnThread::StartBranch { branch, name }),
        on(OnThread::OpenSegment {
            branch,
            session,
            segment,
        }),
        Operation::NameProject(NameProject {
            id: OperationId::new(),
            project,
            name: "app".to_owned(),
        }),
    ];
    client.operate(operations.clone(), LIMIT).unwrap();
    let records = || client.status(LIMIT).unwrap().store.records;
    let written = records();
    client.operate(operations.clone(), LIMIT).unwrap();
    assert_eq!(records(), written);

    operations.push(on(OnThread::FoldBranch { branch }));
    let refused = client.operate(operations, LIMIT).unwrap_err();
    assert!(
        matches!(&refused, Error::OperationRefused { done: 6, of: 7, why } if why.contains("is open")),
        "{refused}"
    );

    let listed = ListedThread {
        id: thread,
        project,
        project_name: Some("app".to_owned()),
        name: "main".to_owned(),
    };
    for of in [None, Some(project)] {
        assert_eq!(client.threads(of, LIMIT).unwrap(), slice::from_ref(&listed));
    }
    assert_eq!(client.threads(Some(ProjectId::new()), LIMIT).unwrap(), []);
    let told = client.thread(thread, LIMIT).unwrap();
    assert_eq!((told.project, &*told.name), (project, "main"));
    let turn = &told.branches[0].stack[0].turns[0];
    assert_eq!((&*turn.addresses[0], &turn.items), ("b0.0", &vec![item.id]));
    let at = "b0.0.0".parse().unwrap();
    let items = client.items_at(thread, at, Portion::default(), LIMIT);
    let told = client.item(item.id, LIMIT).unwrap();
    assert_eq!((told.id, &told.content), (item.id, &item.content));
    assert_eq!(items.unwrap().items, [told]);
    let missing = client.item(ItemId::new(), LIMIT).unwrap_err();
    assert!(
        matches!(&missing, Error::Refused { status, .. } if status.as_u16() == 404),
        "{missing}"
    );

    assert_eq!(client.export(LIMIT).unwrap().folder, export);
    let [text, other] = ["text", "other"].map(|name| folder.path().join(name));
    ai_server::write_text(&export, &text).unwrap();
    let device = client.status(LIMIT).unwrap().store.device;
    let text = fs::read(text.join(format!("{device}.jsonl"))).unwrap();
    let compressed = export.join(format!("records/{device}.jsonl.gz"));
    let mut gzip = Command::new("gzip");
    let unpacked = gzip.arg("-dc").arg(compressed).output().unwrap();
    assert!(text == unpacked.stdout);
    let lines = text.iter().filter(|byte| **byte == b'\n');
    assert_eq!(lines.count() as u64, written);

    fs::create_dir(&other).unwrap();
    fs::write(other.join("mine"), "").unwrap();
    ai_server::write_text(&export, &other).unwrap_err();
    assert_eq!(fs::read_dir(other).unwrap().count(), 1);
    server.stop().unwrap();
}
