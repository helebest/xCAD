use proptest::prelude::*;
use tempfile::TempDir;
use xcad_storage::{
    format_u64_hex, parse_u64_hex, AnnotationMutationOutcome, AnnotationPatchInput,
    NewAnnotationInput, NewAnnotationReplyInput, NewBookmarkInput, NewDocumentInput,
    NewLayoutV3Input, NewRevisionInput, PackStore, ReplyMutationOutcome, ReviewSnapshotRecord,
    StorageRepo, VolumeKind, ANNOTATION_KINDS, XCAD_SCHEMA_VERSION,
};

fn make_doc(doc_id: &str, title: &str, created_at_ms: i64) -> NewDocumentInput {
    NewDocumentInput {
        doc_id: doc_id.to_string(),
        title: title.to_string(),
        created_at_ms,
    }
}

fn make_rev(rev_id: &str, doc_id: &str, rev_no: i64, created_at_ms: i64) -> NewRevisionInput {
    NewRevisionInput {
        rev_id: rev_id.to_string(),
        doc_id: doc_id.to_string(),
        rev_no,
        source_sha256: format!("sha-{rev_id}"),
        source_format: "dxf".to_string(),
        source_vol_seq: 1,
        source_offset: 0,
        source_stored_len: 128,
        source_raw_len: Some(128),
        status: "ready".to_string(),
        created_at_ms,
    }
}

fn make_layout(layout_id: &str, rev_id: &str, idx: i64, name: &str) -> NewLayoutV3Input {
    NewLayoutV3Input {
        layout_id: layout_id.to_string(),
        rev_id: rev_id.to_string(),
        layout_index: idx,
        name: name.to_string(),
        is_paper: idx > 0,
        xcf_vol_seq: 1,
        xcf_offset: 0,
        xcf_stored_len: 64,
        xcf_raw_len: 128,
        etag: format!("etag-{layout_id}"),
        prim_count: 10,
        xcf_mode: 0,
        tile_count: 0,
        conversion_state: "ready".to_string(),
        layout_generation: 1,
        search_vol_seq: 0,
        search_offset: 0,
        search_stored_len: 0,
        search_raw_len: 0,
        search_etag: String::new(),
        encoder_version: 2,
    }
}

#[test]
fn five_collab_tables_multi_revision_and_cursor_pagination() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("m4a_meta.sqlite3");
    let repo = StorageRepo::open(&db_path).unwrap();
    assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
    assert_eq!(XCAD_SCHEMA_VERSION, 2);

    // Insert 3 documents to test stable cursor pagination + multi-revision upgrade on doc-1.
    for (idx, ts) in [(1, 1_000i64), (2, 2_000i64), (3, 2_000i64)] {
        let doc_id = format!("doc-{idx}");
        let rev_id = format!("rev-{idx}-1");
        let lay_id = format!("lay-{idx}-1");
        repo.insert_document_bundle_v3(
            &make_doc(&doc_id, &format!("plan-{idx}.dxf"), ts),
            &make_rev(&rev_id, &doc_id, 1, ts),
            &[make_layout(&lay_id, &rev_id, 0, "Model")],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
    }

    // Upgrade doc-1 to V2 atomically via insert_revision_bundle_v3 (rev_no auto-increments to 2).
    let next_rev_no = repo
        .insert_revision_bundle_v3(
            "doc-1",
            &make_rev("rev-1-2", "doc-1", 0, 3_500),
            &[
                make_layout("lay-1-2-m", "rev-1-2", 0, "Model"),
                make_layout("lay-1-2-p", "rev-1-2", 1, "Layout1"),
            ],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap()
        .expect("doc-1 must exist");
    assert_eq!(next_rev_no, 2);

    // Unknown document returns Ok(None).
    let missing_rev = repo
        .insert_revision_bundle_v3(
            "doc-missing",
            &make_rev("rev-x", "doc-missing", 0, 4_000),
            &[],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
    assert!(missing_rev.is_none());

    // Revisions are returned newest-first (rev_no DESC).
    let revs = repo.list_revisions_for_document("doc-1").unwrap();
    assert_eq!(revs.len(), 2);
    assert_eq!(revs[0].rev_id, "rev-1-2");
    assert_eq!(revs[0].rev_no, 2);
    assert_eq!(revs[1].rev_id, "rev-1-1");
    assert_eq!(revs[1].rev_no, 1);

    // Latest detail points to V2; historical revision query returns V1 cleanly.
    let latest = repo.get_document_detail("doc-1").unwrap().unwrap();
    assert_eq!(latest.document.latest_rev_id.as_deref(), Some("rev-1-2"));
    assert_eq!(latest.document.updated_at_ms, 3_500);
    assert_eq!(latest.layouts.len(), 2);

    let v1_detail = repo
        .get_document_revision_detail("doc-1", "rev-1-1")
        .unwrap()
        .unwrap();
    assert_eq!(v1_detail.revision.as_ref().unwrap().rev_no, 1);
    assert_eq!(v1_detail.layouts.len(), 1);
    assert_eq!(v1_detail.layouts[0].layout_id, "lay-1-1");
    assert!(repo
        .get_document_revision_detail("doc-2", "rev-1-1")
        .unwrap()
        .is_none());

    // Cursor pagination: ordered by created_at_ms DESC, doc_id ASC -> doc-2, doc-3, doc-1.
    let page1 = repo.list_documents_page(2, None, None).unwrap();
    assert_eq!(page1.items.len(), 2);
    assert_eq!(page1.items[0].doc_id, "doc-2");
    assert_eq!(page1.items[1].doc_id, "doc-3");
    assert!(page1.next_cursor.is_some());

    let page2 = repo
        .list_documents_page(2, page1.next_cursor.as_deref(), None)
        .unwrap();
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].doc_id, "doc-1");
    assert!(page2.next_cursor.is_none());

    // Scoped pagination filters to doc_scope only.
    let scoped = repo.list_documents_page(10, None, Some("doc-3")).unwrap();
    assert_eq!(scoped.items.len(), 1);
    assert_eq!(scoped.items[0].doc_id, "doc-3");
    assert!(scoped.next_cursor.is_none());
}

#[test]
fn review_snapshots_dedup_across_docs_enforce_isolation_and_bookmarks_crud() {
    let dir = TempDir::new().unwrap();
    let repo = StorageRepo::open(dir.path().join("snap_bm.sqlite3")).unwrap();
    let pack = PackStore::open(dir.path().join("packs")).unwrap();

    for id in ["doc-a", "doc-b"] {
        repo.insert_document_bundle_v3(
            &make_doc(id, &format!("{id}.dxf"), 1_000),
            &make_rev(&format!("rev-{id}"), id, 1, 1_000),
            &[make_layout(
                &format!("lay-{id}"),
                &format!("rev-{id}"),
                0,
                "Model",
            )],
            &[],
            &[],
            &[],
            &[],
        )
        .unwrap();
    }

    // Store snapshot bytes into VolumeKind::ReviewMedia (vol=3) with hash > i64::MAX.
    let high_hash: u64 = 0xF123_4567_89AB_CDEF;
    assert_eq!(format_u64_hex(high_hash), "f123456789abcdef");
    assert_eq!(parse_u64_hex("f123456789abcdef"), Some(high_hash));
    let png_payload = b"\x89PNG\r\n\x1a\nsynthetic-snapshot-bytes";
    let slice = pack
        .append_raw(VolumeKind::ReviewMedia, png_payload)
        .unwrap();
    assert_eq!(slice.volume_kind.volume_id(), 3);

    let rec = ReviewSnapshotRecord {
        snapshot_hash64: high_hash,
        mime_type: "image/png".to_string(),
        width: 320,
        height: 240,
        vol_seq: slice.vol_seq,
        offset: slice.offset,
        stored_len: slice.stored_len,
    };

    // Grant access only to doc-a first: doc-a sees it, doc-b is isolated (None).
    assert!(repo
        .upsert_review_snapshot_and_grant_access("doc-a", &rec, 2_000)
        .unwrap());
    let found_a = repo
        .get_review_snapshot_for_document("doc-a", high_hash)
        .unwrap()
        .expect("doc-a owns snapshot access");
    assert_eq!(found_a.snapshot_hash64, high_hash);
    assert_eq!(found_a.width, 320);
    assert!(repo
        .get_review_snapshot_for_document("doc-b", high_hash)
        .unwrap()
        .is_none());

    // Cross-document deduplication: granting same snapshot_hash64 to doc-b reuses the single row.
    assert!(repo
        .upsert_review_snapshot_and_grant_access("doc-b", &rec, 2_500)
        .unwrap());
    let found_b = repo
        .get_review_snapshot_for_document("doc-b", high_hash)
        .unwrap()
        .expect("doc-b now has snapshot access");
    assert_eq!(found_b.offset, found_a.offset);
    assert_eq!(
        repo.get_review_snapshot_by_hash(high_hash)
            .unwrap()
            .unwrap()
            .stored_len,
        slice.stored_len
    );

    // Bookmarks CRUD with Unicode NFC + trim layout normalization.
    let bm = repo
        .create_bookmark(&NewBookmarkInput {
            bookmark_id: "bm-1".to_string(),
            doc_id: "doc-a".to_string(),
            layout_name: "  Cafe\u{0301}  ".to_string(),
            title: "Stairwell Detail".to_string(),
            bbox_wcs_json: "[0.0,0.0,100.0,80.0]".to_string(),
            author_name: "Alice".to_string(),
            created_at_ms: 3_000,
        })
        .unwrap();
    assert_eq!(bm.layout_name, "Caf\u{00e9}");

    let list = repo.list_bookmarks("doc-a", Some("Caf\u{00e9}")).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].title, "Stairwell Detail");

    let updated = repo
        .update_bookmark("doc-a", "bm-1", Some("Stairwell A"), None)
        .unwrap()
        .unwrap();
    assert_eq!(updated.title, "Stairwell A");
    assert!(repo
        .update_bookmark("doc-b", "bm-1", Some("WrongDoc"), None)
        .unwrap()
        .is_none());

    assert!(repo.delete_bookmark("doc-a", "bm-1").unwrap());
    assert!(!repo.delete_bookmark("doc-a", "bm-1").unwrap());
    assert!(repo.list_bookmarks("doc-a", None).unwrap().is_empty());
}

fn seed_doc_with_two_revs(repo: &StorageRepo, doc_id: &str) {
    repo.insert_document_bundle_v3(
        &make_doc(doc_id, &format!("{doc_id}.dxf"), 1_000),
        &make_rev(&format!("{doc_id}-r1"), doc_id, 1, 1_000),
        &[make_layout(
            &format!("{doc_id}-l1"),
            &format!("{doc_id}-r1"),
            0,
            "Model",
        )],
        &[],
        &[],
        &[],
        &[],
    )
    .unwrap();
    repo.insert_revision_bundle_v3(
        doc_id,
        &make_rev(&format!("{doc_id}-r2"), doc_id, 2, 2_000),
        &[make_layout(
            &format!("{doc_id}-l2"),
            &format!("{doc_id}-r2"),
            0,
            "Model",
        )],
        &[],
        &[],
        &[],
        &[],
    )
    .unwrap();
}

fn sample_annotation_input(id: &str, doc_id: &str, kind: &str, handle: u64) -> NewAnnotationInput {
    NewAnnotationInput {
        annotation_id: id.to_string(),
        doc_id: doc_id.to_string(),
        created_rev_id: format!("{doc_id}-r1"),
        layout_name: " Model ".to_string(),
        kind: kind.to_string(),
        anchor_mode: if handle != 0 {
            "entity".to_string()
        } else {
            "manual_wcs".to_string()
        },
        entity_handle: handle,
        viewport_id: 0,
        entity_geom_hash32: 0x1234_5678,
        entity_bbox_wcs_json: Some("[0.0,0.0,10.0,10.0]".to_string()),
        anchor_wcs_json: "[5.0,5.0]".to_string(),
        geometry_json: r#"{"points":[[5.0,5.0],[15.0,15.0]]}"#.to_string(),
        style_json: r#"{"color":"red","lineWidth":2}"#.to_string(),
        content_text: "Check beam clearance".to_string(),
        status: "open".to_string(),
        severity: "major".to_string(),
        assignee: "designer-1".to_string(),
        author_sub: "rev-1".to_string(),
        author_name: "Reviewer".to_string(),
        author_role: "reviewer".to_string(),
        snapshot_hash64: None,
        attachments_json: "[]".to_string(),
        created_at_ms: 1_500,
    }
}

#[test]
fn annotations_17_kinds_7field_merge_replies_reanchor_and_soft_delete() {
    let dir = TempDir::new().unwrap();
    let repo = StorageRepo::open(dir.path().join("ann.sqlite3")).unwrap();
    seed_doc_with_two_revs(&repo, "doc-1");
    seed_doc_with_two_revs(&repo, "doc-2");

    // 1. All 17 kinds succeed; invalid kind & entity mode with handle=0 fail CHECK constraints.
    assert_eq!(ANNOTATION_KINDS.len(), 17);
    for (i, kind) in ANNOTATION_KINDS.iter().enumerate() {
        let handle = if i == 0 {
            0xCAFE_BABE_DEAD_BEEFu64 // > i64::MAX
        } else {
            (i as u64) + 1
        };
        let created = repo
            .create_annotation(&sample_annotation_input(
                &format!("ann-k-{i}"),
                "doc-1",
                kind,
                handle,
            ))
            .unwrap();
        assert_eq!(created.entity_handle, handle);
        assert_eq!(created.layout_name, "Model");
        assert_eq!(created.created_rev_id, "doc-1-r1");
        assert_eq!(created.anchored_rev_id, "doc-1-r1");
        assert_eq!(created.item_rev, 1);
    }

    assert!(repo
        .create_annotation(&sample_annotation_input(
            "ann-bad-kind",
            "doc-1",
            "bogus",
            1
        ))
        .is_err());

    let mut bad_entity = sample_annotation_input("ann-bad-handle", "doc-1", "text", 0);
    bad_entity.anchor_mode = "entity".to_string();
    assert!(repo.create_annotation(&bad_entity).is_err());

    // 2. Grant a vol=3 snapshot to doc-1 only; verify cross-doc binding is rejected.
    let snap_hash = 0x9999_8888_7777_6666u64;
    let snap_rec = ReviewSnapshotRecord {
        snapshot_hash64: snap_hash,
        mime_type: "image/png".to_string(),
        width: 320,
        height: 240,
        vol_seq: 1,
        offset: 0,
        stored_len: 128,
    };
    repo.upsert_review_snapshot_and_grant_access("doc-1", &snap_rec, 2_000)
        .unwrap();

    // 3. Disjoint 7-field concurrent edits from base_rev = 1 MUST 100% auto-merge!
    let r2 = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            1,
            &AnnotationPatchInput {
                geometry_json: Some(r#"{"points":[[6.0,6.0],[16.0,16.0]]}"#.to_string()),
                anchor_wcs_json: Some("[6.0,6.0]".to_string()),
                ..Default::default()
            },
            2_100,
        )
        .unwrap();
    let AnnotationMutationOutcome::Updated(ann2) = r2 else {
        panic!("expected Updated on geometry patch");
    };
    assert_eq!(ann2.item_rev, 2);
    assert_eq!(ann2.field_revs.geometry, 2);
    assert_eq!(ann2.field_revs.status, 1);

    // Client B still has stale base_rev = 1, updates status -> auto-merges cleanly!
    let r3 = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            1,
            &AnnotationPatchInput {
                status: Some("resolved".to_string()),
                ..Default::default()
            },
            2_200,
        )
        .unwrap();
    let AnnotationMutationOutcome::Updated(ann3) = r3 else {
        panic!("expected disjoint status patch to auto-merge");
    };
    assert_eq!(ann3.item_rev, 3);
    assert_eq!(ann3.field_revs.geometry, 2);
    assert_eq!(ann3.field_revs.status, 3);

    // Background snapshot upload still has base_rev = 1, binds snapshot -> auto-merges cleanly!
    let r4 = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            1,
            &AnnotationPatchInput {
                snapshot_hash64: Some(Some(snap_hash)),
                ..Default::default()
            },
            2_300,
        )
        .unwrap();
    let AnnotationMutationOutcome::Updated(ann4) = r4 else {
        panic!("expected disjoint snapshot patch to auto-merge");
    };
    assert_eq!(ann4.item_rev, 4);
    assert_eq!(ann4.snapshot_hash64, Some(snap_hash));
    assert_eq!(ann4.field_revs.snapshot, 4);

    // Same-field stale base_rev (base_rev=2 < field_revs.status=3) with different value -> 409 Conflict!
    let conflict = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            2,
            &AnnotationPatchInput {
                status: Some("closed".to_string()),
                ..Default::default()
            },
            2_400,
        )
        .unwrap();
    match conflict {
        AnnotationMutationOutcome::Conflict {
            latest,
            conflicting_fields,
        } => {
            assert_eq!(latest.item_rev, 4);
            assert_eq!(conflicting_fields, vec!["status".to_string()]);
        }
        other => panic!("expected Conflict, got {other:?}"),
    }

    // 4. Reply with status_transition atomically advances item_rev & field_revs.status,
    //    and rejects stale or future base_rev with Conflict without inserting a reply.
    let stale_reply = repo
        .add_annotation_reply(
            "doc-1",
            "ann-k-0",
            &NewAnnotationReplyInput {
                reply_id: "rep-stale".to_string(),
                author_sub: "rev-1".to_string(),
                author_name: "Reviewer".to_string(),
                author_role: "reviewer".to_string(),
                body: "Stale transition".to_string(),
                status_transition: Some("closed".to_string()),
                base_rev: Some(1),
                created_at_ms: 2_450,
            },
        )
        .unwrap();
    assert!(matches!(
        stale_reply,
        ReplyMutationOutcome::Conflict { ref conflicting_fields, .. } if conflicting_fields == &vec!["status".to_string()]
    ));

    // Future base_rev (> item_rev) must Conflict on patch, reply, and reanchor; base_rev < 1 must error.
    assert!(repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            0,
            &AnnotationPatchInput::default(),
            2_460
        )
        .is_err());
    let future_patch = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            99,
            &AnnotationPatchInput {
                content_text: Some("Future".to_string()),
                ..Default::default()
            },
            2_470,
        )
        .unwrap();
    assert!(matches!(
        future_patch,
        AnnotationMutationOutcome::Conflict { .. }
    ));

    let reply_out = repo
        .add_annotation_reply(
            "doc-1",
            "ann-k-0",
            &NewAnnotationReplyInput {
                reply_id: "rep-1".to_string(),
                author_sub: "rev-1".to_string(),
                author_name: "Reviewer".to_string(),
                author_role: "reviewer".to_string(),
                body: "Verified fixed".to_string(),
                status_transition: Some("closed".to_string()),
                base_rev: Some(4),
                created_at_ms: 2_500,
            },
        )
        .unwrap();
    let ReplyMutationOutcome::Added { annotation, reply } = reply_out else {
        panic!("expected Added reply");
    };
    assert_eq!(reply.reply_id, "rep-1");
    assert_eq!(annotation.status, "closed");
    assert_eq!(annotation.item_rev, 5);
    assert_eq!(annotation.field_revs.status, 5);

    // Batched list_annotations returns exactly rep-1 (not rep-stale!).
    let listed = repo.list_annotations("doc-1", Some("Model")).unwrap();
    let ann0_replies = &listed
        .iter()
        .find(|(a, _)| a.annotation_id == "ann-k-0")
        .unwrap()
        .1;
    assert_eq!(ann0_replies.len(), 1);
    assert_eq!(ann0_replies[0].reply_id, "rep-1");

    // 5. Reanchor advances anchored_rev_id while keeping created_rev_id immutable!
    let reanchored = repo
        .reanchor_annotation(
            "doc-1",
            "ann-k-0",
            5,
            "doc-1-r2",
            r#"{"points":[[16.0,16.0],[26.0,26.0]]}"#,
            "[16.0,16.0]",
            "[10.0,10.0,20.0,20.0]",
            0xABCD_0002,
            2_600,
        )
        .unwrap();
    let AnnotationMutationOutcome::Updated(ann_re) = reanchored else {
        panic!("expected Updated on reanchor");
    };
    assert_eq!(ann_re.created_rev_id, "doc-1-r1");
    assert_eq!(ann_re.anchored_rev_id, "doc-1-r2");
    assert_eq!(ann_re.entity_geom_hash32, 0xABCD_0002);
    assert_eq!(ann_re.item_rev, 6);
    assert_eq!(ann_re.field_revs.geometry, 6);

    // 6. Single soft-delete blocks all subsequent writes (no resurrection!).
    let del_out = repo
        .soft_delete_annotation("doc-1", "ann-k-0", 2_700)
        .unwrap();
    assert!(matches!(del_out, AnnotationMutationOutcome::Updated(_)));
    assert!(repo.get_annotation("doc-1", "ann-k-0").unwrap().is_none());

    let post_del_patch = repo
        .patch_annotation_optimistic(
            "doc-1",
            "ann-k-0",
            6,
            &AnnotationPatchInput {
                content_text: Some("Resurrect?".to_string()),
                ..Default::default()
            },
            2_800,
        )
        .unwrap();
    assert!(matches!(
        post_del_patch,
        AnnotationMutationOutcome::Deleted { .. }
    ));

    let post_del_reply = repo
        .add_annotation_reply(
            "doc-1",
            "ann-k-0",
            &NewAnnotationReplyInput {
                reply_id: "rep-2".to_string(),
                author_sub: "rev-1".to_string(),
                author_name: "Reviewer".to_string(),
                author_role: "reviewer".to_string(),
                body: "Late reply".to_string(),
                status_transition: None,
                base_rev: None,
                created_at_ms: 2_900,
            },
        )
        .unwrap();
    assert!(matches!(
        post_del_reply,
        ReplyMutationOutcome::Deleted { .. }
    ));
    let raw_tombstone = repo
        .get_annotation_raw("doc-1", "ann-k-0")
        .unwrap()
        .unwrap();
    assert!(raw_tombstone.0.deleted_at_ms.is_some());

    // 7. A-09 batch layout soft-delete clears remaining 16 annotations atomically.
    let cleared = repo
        .soft_delete_annotations_for_layout("doc-1", "Model", 3_000)
        .unwrap();
    assert_eq!(cleared, ANNOTATION_KINDS.len() - 1);
    assert!(repo
        .list_annotations("doc-1", Some("Model"))
        .unwrap()
        .is_empty());
}

#[derive(Clone, Debug)]
enum P15Op {
    Patch {
        base_rev_offset: u8, // 0 = current, 1 = current-1, 2 = 1 (stale)
        field_mask: u8,      // bits 0..7 -> 7 field groups
        val_seed: u8,
    },
    ReplyWithStatus {
        status_idx: u8,
    },
    Reanchor {
        base_rev_offset: u8,
        val_seed: u8,
    },
    SoftDelete,
}

fn p15_op_strategy() -> impl Strategy<Value = P15Op> {
    prop_oneof![
        8 => (0u8..=2, 1u8..128, any::<u8>()).prop_map(|(base_rev_offset, field_mask, val_seed)| {
            P15Op::Patch {
                base_rev_offset,
                field_mask,
                val_seed,
            }
        }),
        2 => (0u8..5).prop_map(|status_idx| P15Op::ReplyWithStatus { status_idx }),
        2 => (0u8..=2, any::<u8>()).prop_map(|(base_rev_offset, val_seed)| P15Op::Reanchor {
            base_rev_offset,
            val_seed,
        }),
        1 => Just(P15Op::SoftDelete),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn p15_optimistic_7field_merge_and_soft_delete_state_machine(ops in prop::collection::vec(p15_op_strategy(), 1..25)) {
        let dir = TempDir::new().unwrap();
        let repo = StorageRepo::open(dir.path().join("p15.sqlite3")).unwrap();
        seed_doc_with_two_revs(&repo, "doc-p15");

        // Pre-authorize two review snapshots for snapshot field group mutations.
        let snap1 = 0xAA00_0000_0000_0001u64;
        let snap2 = 0xBB00_0000_0000_0002u64;
        for (i, h) in [snap1, snap2].into_iter().enumerate() {
            repo.upsert_review_snapshot_and_grant_access(
                "doc-p15",
                &ReviewSnapshotRecord {
                    snapshot_hash64: h,
                    mime_type: "image/png".to_string(),
                    width: 64,
                    height: 64,
                    vol_seq: 1,
                    offset: (i as u64) * 64,
                    stored_len: 32,
                },
                1_000,
            ).unwrap();
        }

        let mut model = repo
            .create_annotation(&sample_annotation_input("ann-p15", "doc-p15", "rect", 42))
            .unwrap();
        let statuses = ["open", "replied", "resolved", "closed", "reopened"];
        let severities = ["info", "minor", "major", "critical"];
        let mut deleted = false;
        let mut ts = 2_000i64;

        for (step, op) in ops.into_iter().enumerate() {
            ts += 10;
            match op {
                P15Op::Patch { base_rev_offset, field_mask, val_seed } => {
                    let base_rev = match base_rev_offset {
                        0 => model.item_rev,
                        1 => (model.item_rev - 1).max(1),
                        _ => 1,
                    };
                    let mut patch = AnnotationPatchInput::default();
                    let mut expected_conflicts = Vec::new();
                    let mut any_change = false;

                    if (field_mask & (1 << 0)) != 0 {
                        let g = format!(r#"{{"v":{val_seed}}}"#);
                        if g != model.geometry_json {
                            any_change = true;
                            if model.field_revs.geometry > base_rev {
                                expected_conflicts.push("geometry".to_string());
                            }
                        }
                        patch.geometry_json = Some(g);
                    }
                    if (field_mask & (1 << 1)) != 0 {
                        let s = format!(r#"{{"color":"blue","w":{}}}"#, (val_seed % 4) + 1);
                        if s != model.style_json {
                            any_change = true;
                            if model.field_revs.style > base_rev {
                                expected_conflicts.push("style".to_string());
                            }
                        }
                        patch.style_json = Some(s);
                    }
                    if (field_mask & (1 << 2)) != 0 {
                        let c = format!("note-{val_seed}");
                        if c != model.content_text {
                            any_change = true;
                            if model.field_revs.content_text > base_rev {
                                expected_conflicts.push("contentText".to_string());
                            }
                        }
                        patch.content_text = Some(c);
                    }
                    if (field_mask & (1 << 3)) != 0 {
                        let st = statuses[(val_seed as usize) % statuses.len()].to_string();
                        if st != model.status {
                            any_change = true;
                            if model.field_revs.status > base_rev {
                                expected_conflicts.push("status".to_string());
                            }
                        }
                        patch.status = Some(st);
                    }
                    if (field_mask & (1 << 4)) != 0 {
                        let sev = severities[(val_seed as usize) % severities.len()].to_string();
                        if sev != model.severity {
                            any_change = true;
                            if model.field_revs.severity > base_rev {
                                expected_conflicts.push("severity".to_string());
                            }
                        }
                        patch.severity = Some(sev);
                    }
                    if (field_mask & (1 << 5)) != 0 {
                        let a = format!("user-{}", val_seed % 3);
                        if a != model.assignee {
                            any_change = true;
                            if model.field_revs.assignee > base_rev {
                                expected_conflicts.push("assignee".to_string());
                            }
                        }
                        patch.assignee = Some(a);
                    }
                    if (field_mask & (1 << 6)) != 0 {
                        let sn = match val_seed % 3 {
                            0 => None,
                            1 => Some(snap1),
                            _ => Some(snap2),
                        };
                        if sn != model.snapshot_hash64 {
                            any_change = true;
                            if model.field_revs.snapshot > base_rev {
                                expected_conflicts.push("snapshot".to_string());
                            }
                        }
                        patch.snapshot_hash64 = Some(sn);
                    }

                    let out = repo
                        .patch_annotation_optimistic("doc-p15", "ann-p15", base_rev, &patch, ts)
                        .unwrap();

                    if deleted {
                        prop_assert!(
                            matches!(out, AnnotationMutationOutcome::Deleted { .. }),
                            "expected Deleted after soft_delete"
                        );
                    } else if !expected_conflicts.is_empty() {
                        match out {
                            AnnotationMutationOutcome::Conflict { latest, conflicting_fields } => {
                                prop_assert_eq!(latest.item_rev, model.item_rev);
                                prop_assert_eq!(conflicting_fields, expected_conflicts);
                            }
                            other => prop_assert!(false, "expected Conflict, got {:?}", other),
                        }
                    } else {
                        match out {
                            AnnotationMutationOutcome::Updated(updated) => {
                                if any_change {
                                    prop_assert_eq!(updated.item_rev, model.item_rev + 1);
                                } else {
                                    prop_assert_eq!(updated.item_rev, model.item_rev);
                                }
                                model = updated;
                            }
                            other => prop_assert!(false, "expected Updated, got {:?}", other),
                        }
                    }
                }
                P15Op::ReplyWithStatus { status_idx } => {
                    let st = statuses[(status_idx as usize) % statuses.len()].to_string();
                    let out = repo.add_annotation_reply(
                        "doc-p15",
                        "ann-p15",
                        &NewAnnotationReplyInput {
                            reply_id: format!("rep-{step}"),
                            author_sub: "rev".to_string(),
                            author_name: "Rev".to_string(),
                            author_role: "reviewer".to_string(),
                            body: format!("reply {step}"),
                            status_transition: Some(st.clone()),
                            base_rev: None,
                            created_at_ms: ts,
                        },
                    ).unwrap();
                    if deleted {
                        prop_assert!(
                            matches!(out, ReplyMutationOutcome::Deleted { .. }),
                            "expected Deleted reply after soft_delete"
                        );
                    } else {
                        match out {
                            ReplyMutationOutcome::Added { annotation, .. } => {
                                prop_assert_eq!(annotation.status.as_str(), st.as_str());
                                prop_assert_eq!(annotation.item_rev, model.item_rev + 1);
                                prop_assert_eq!(annotation.field_revs.status, annotation.item_rev);
                                model = annotation;
                            }
                            other => prop_assert!(false, "expected Added, got {:?}", other),
                        }
                    }
                }
                P15Op::Reanchor { base_rev_offset, val_seed } => {
                    let base_rev = match base_rev_offset {
                        0 => model.item_rev,
                        1 => (model.item_rev - 1).max(1),
                        _ => 1,
                    };
                    let out = repo.reanchor_annotation(
                        "doc-p15",
                        "ann-p15",
                        base_rev,
                        "doc-p15-r2",
                        &format!(r#"{{"re":{val_seed}}}"#),
                        "[9.0,9.0]",
                        "[8.0,8.0,10.0,10.0]",
                        u32::from(val_seed),
                        ts,
                    ).unwrap();
                    if deleted {
                        prop_assert!(
                            matches!(out, AnnotationMutationOutcome::Deleted { .. }),
                            "expected Deleted reanchor after soft_delete"
                        );
                    } else if model.field_revs.geometry > base_rev {
                        prop_assert!(
                            matches!(out, AnnotationMutationOutcome::Conflict { .. }),
                            "expected Conflict reanchor on stale geometry rev"
                        );
                    } else {
                        match out {
                            AnnotationMutationOutcome::Updated(updated) => {
                                prop_assert_eq!(updated.created_rev_id.as_str(), "doc-p15-r1");
                                prop_assert_eq!(updated.anchored_rev_id.as_str(), "doc-p15-r2");
                                prop_assert_eq!(updated.item_rev, model.item_rev + 1);
                                model = updated;
                            }
                            other => prop_assert!(false, "expected Updated, got {:?}", other),
                        }
                    }
                }
                P15Op::SoftDelete => {
                    let out = repo.soft_delete_annotation("doc-p15", "ann-p15", ts).unwrap();
                    if deleted {
                        prop_assert!(
                            matches!(out, AnnotationMutationOutcome::Deleted { .. }),
                            "expected Deleted on repeated soft_delete"
                        );
                    } else {
                        prop_assert!(matches!(out, AnnotationMutationOutcome::Updated(_)));
                        deleted = true;
                    }
                }
            }
        }
    }
}

#[test]
fn pre_existing_16_kind_db_migrates_idempotently_to_17_kinds_and_attachments_json() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("legacy_v2_16kinds.sqlite3");

    // Seed a genuine pre-Iter3 SQLite database with the old 16-kind CHECK and NO attachments_json column.
    {
        let repo = StorageRepo::open(&db_path).unwrap();
        seed_doc_with_two_revs(&repo, "doc-legacy");
        drop(repo);

        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE xcad_annotation_replies;
             DROP TABLE xcad_annotations;
             CREATE TABLE xcad_annotations (
                 annotation_id TEXT PRIMARY KEY,
                 doc_id TEXT NOT NULL REFERENCES xcad_documents(doc_id) ON DELETE CASCADE,
                 created_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
                 anchored_rev_id TEXT NOT NULL REFERENCES xcad_revisions(rev_id),
                 layout_name TEXT NOT NULL,
                 kind TEXT NOT NULL CHECK (kind IN (
                     'text', 'leader-arrow', 'leader-ortho',
                     'rev-cloud-rect', 'rev-cloud-poly', 'rev-cloud-leader',
                     'line', 'arrow', 'polyline',
                     'rect', 'circle', 'ellipse', 'polygon',
                     'highlighter', 'freehand', 'stamp'
                 )),
                 anchor_mode TEXT NOT NULL CHECK (anchor_mode IN ('entity', 'manual_wcs')),
                 entity_handle INTEGER NOT NULL DEFAULT 0,
                 viewport_id INTEGER NOT NULL DEFAULT 0,
                 entity_geom_hash32 INTEGER NOT NULL DEFAULT 0,
                 entity_bbox_wcs_json TEXT,
                 anchor_wcs_json TEXT NOT NULL,
                 geometry_json TEXT NOT NULL,
                 style_json TEXT NOT NULL,
                 content_text TEXT NOT NULL DEFAULT '',
                 status TEXT NOT NULL CHECK (status IN ('open', 'replied', 'resolved', 'closed', 'reopened')),
                 severity TEXT NOT NULL CHECK (severity IN ('info', 'minor', 'major', 'critical')),
                 assignee TEXT NOT NULL DEFAULT '',
                 author_sub TEXT NOT NULL,
                 author_name TEXT NOT NULL,
                 author_role TEXT NOT NULL,
                 snapshot_hash64 INTEGER REFERENCES xcad_review_snapshots(snapshot_hash64),
                 item_rev INTEGER NOT NULL DEFAULT 1,
                 field_revs_json TEXT NOT NULL,
                 deleted_at_ms INTEGER,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 CHECK (anchor_mode != 'entity' OR entity_handle != 0)
             );
             CREATE TABLE xcad_annotation_replies (
                 reply_id TEXT PRIMARY KEY,
                 annotation_id TEXT NOT NULL REFERENCES xcad_annotations(annotation_id) ON DELETE CASCADE,
                 author_sub TEXT NOT NULL,
                 author_name TEXT NOT NULL,
                 author_role TEXT NOT NULL,
                 body TEXT NOT NULL,
                 status_transition TEXT CHECK (
                     status_transition IS NULL
                     OR status_transition IN ('open', 'replied', 'resolved', 'closed', 'reopened')
                 ),
                 created_at_ms INTEGER NOT NULL
             );
             INSERT INTO xcad_annotations VALUES (
                 'ann-old-1', 'doc-legacy', 'doc-legacy-r1', 'doc-legacy-r1', 'Model',
                 'text', 'manual_wcs', 0, 0, 0, NULL, '[1.0,2.0]', '{\"params\":[1,2,10,6,0]}',
                 '{\"color\":\"red\"}', 'Legacy note', 'open', 'minor', '', 'u1', 'Legacy User',
                 'reviewer', NULL, 1, '{\"geometry\":1,\"style\":1,\"content_text\":1,\"status\":1,\"severity\":1,\"assignee\":1,\"snapshot\":1}',
                 NULL, 1000, 1000
             );
             INSERT INTO xcad_annotation_replies VALUES (
                 'rep-old-1', 'ann-old-1', 'u2', 'User 2', 'designer', 'Legacy reply', NULL, 1100
             );
             PRAGMA foreign_keys = ON;",
        )
        .unwrap();
    }

    // Re-open with StorageRepo::open -> must idempotently migrate attachments_json + 17-kind CHECK.
    let repo = StorageRepo::open(&db_path).unwrap();
    assert_eq!(repo.schema_version().unwrap(), XCAD_SCHEMA_VERSION);
    let (legacy_ann, legacy_replies) = repo
        .get_annotation("doc-legacy", "ann-old-1")
        .unwrap()
        .expect("legacy annotation preserved");
    assert_eq!(legacy_ann.content_text, "Legacy note");
    assert_eq!(legacy_ann.attachments_json, "[]");
    assert_eq!(legacy_replies.len(), 1);
    assert_eq!(legacy_replies[0].body, "Legacy reply");

    // Creating a photo-pin annotation with attachments_json succeeds on the migrated DB!
    let mut photo_in = sample_annotation_input("ann-photo-1", "doc-legacy", "photo-pin", 0);
    photo_in.anchor_mode = "manual_wcs".to_string();
    photo_in.geometry_json = r#"{"params":[512000.0,3450000.0,16.0]}"#.to_string();
    photo_in.attachments_json =
        r#"[{"imageUrl":"https://cdn.example/site-1.jpg","caption":"Beam joint"}]"#.to_string();
    let created = repo.create_annotation(&photo_in).unwrap();
    assert_eq!(created.kind, "photo-pin");
    assert_eq!(created.attachments_json, photo_in.attachments_json);

    // Patching attachments_json updates item_rev & field_revs.snapshot cleanly.
    let updated_attachments =
        r#"[{"imageUrl":"https://cdn.example/site-1.jpg","caption":"Updated"}]"#.to_string();
    let patched = repo
        .patch_annotation_optimistic(
            "doc-legacy",
            "ann-photo-1",
            1,
            &AnnotationPatchInput {
                attachments_json: Some(updated_attachments.clone()),
                ..Default::default()
            },
            2_000,
        )
        .unwrap();
    let AnnotationMutationOutcome::Updated(ann_after) = patched else {
        panic!("expected Updated on attachments_json patch");
    };
    assert_eq!(ann_after.item_rev, 2);
    assert_eq!(ann_after.field_revs.snapshot, 2);
    assert_eq!(ann_after.attachments_json, updated_attachments);

    // Re-opening a second time is 100% idempotent.
    drop(repo);
    let repo2 = StorageRepo::open(&db_path).unwrap();
    let (reloaded, _) = repo2
        .get_annotation("doc-legacy", "ann-photo-1")
        .unwrap()
        .unwrap();
    assert_eq!(reloaded.attachments_json, updated_attachments);
}
