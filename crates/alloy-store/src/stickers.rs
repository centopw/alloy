use crate::model::*;
use crate::{Store, StoreError};
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

// Read the stickers.* projection in migration 0010 column order on the hot library path.
fn sticker(row: &rusqlite::Row<'_>) -> rusqlite::Result<StickerRecord> {
    Ok(StickerRecord {
        sticker_id: row.get(0)?,
        pack_id: row.get(1)?,
        position: row.get(2)?,
        remote_id: row.get(3)?,
        emoji: row.get(4)?,
        format: row.get(5)?,
        width: row.get(6)?,
        height: row.get(7)?,
        native_ref: row.get(8)?,
        native_account_id: row.get(9)?,
        catalogue_id: row.get(10)?,
        media_id: row.get(11)?,
        file_path: row.get(12)?,
        animated_path: row.get(13)?,
        still_path: row.get(14)?,
        created_at: row.get(15)?,
    })
}

fn seed_recent(tx: &rusqlite::Transaction<'_>, ids: &[String], at: i64) -> Result<(), StoreError> {
    if !tx.prepare("SELECT 1 FROM sticker_recent")?.exists([])? {
        let mut count = 0;
        for id in ids {
            count += tx.execute(
                "INSERT OR IGNORE INTO sticker_recent(sticker_id,used_at)
                        SELECT sticker_id,?2 FROM stickers WHERE sticker_id=?1",
                params![id, at.saturating_sub(count as i64)],
            )?;
            if count == 20 {
                break;
            }
        }
    }
    Ok(())
}

impl Store {
    pub async fn replace_account_sticker_packs(
        &self,
        account_id: &str,
        packs: Vec<NewStickerPack>,
    ) -> Result<(), StoreError> {
        self.replace_packs(account_id, packs, None)
            .await
            .map(|_| ())
    }

    /// Commit the complete network snapshot before handing obsolete files to the caller.
    pub async fn sync_sticker_packs(
        &self,
        account_id: &str,
        packs: Vec<NewStickerPack>,
        media: HashMap<String, NewMedia>,
    ) -> Result<Vec<String>, StoreError> {
        self.replace_packs(account_id, packs, Some(media)).await
    }

    pub async fn sticker_set_short_name(
        &self,
        pack_id: &str,
    ) -> Result<Option<String>, StoreError> {
        let id = pack_id.to_owned();
        self.with_read_conn(move |c| {
            Ok(c.query_row(
                "SELECT short_name FROM sticker_packs WHERE pack_id=?",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .flatten())
        })
        .await
    }

    async fn replace_packs(
        &self,
        account_id: &str,
        packs: Vec<NewStickerPack>,
        mut media: Option<HashMap<String, NewMedia>>,
    ) -> Result<Vec<String>, StoreError> {
        let account_id = account_id.to_owned();
        self.with_conn(move |c| {
            let tx = c.transaction()?;
            let mut stale = tx
                .prepare("SELECT pack_id FROM sticker_packs WHERE account_id=?")?
                .query_map([&account_id], |r| r.get::<_, String>(0))?
                .collect::<Result<HashSet<_>, _>>()?;
            // A document can appear in a set, favourites and recent simultaneously.
            // Reserve surviving memberships before reusing ids from removed ones.
            let mut previous: HashMap<String, Vec<(String, String)>> = HashMap::new();
            let mut rotations=HashMap::new();
            let mut query = tx.prepare("SELECT s.remote_id,s.pack_id,s.sticker_id,m.media_id,m.remote_ref
                FROM stickers s JOIN sticker_packs p USING(pack_id)
                LEFT JOIN media m ON m.media_id=s.media_id AND m.account_id=p.account_id
                WHERE p.account_id=?")?;
            let mut rows = query.query([&account_id])?;
            while let Some(r) = rows.next()? {
                let remote:String=r.get(0)?;
                if let Some(next)=media.as_ref().and_then(|m|m.get(&remote))
                    && let Some(old)=r.get::<_,Option<String>>(4)?
                    && old!=next.remote_ref {
                    rotations.insert(remote.clone(),r.get::<_,String>(3)?);
                }
                previous.entry(remote).or_default().push((r.get(1)?, r.get(2)?));
            }
            drop(rows);
            drop(query);
            // Never retarget a cache entry that another document or message still uses.
            if !rotations.is_empty(){
                let mut protected=tx.prepare("SELECT media_id FROM messages WHERE media_id IS NOT NULL
                    UNION ALL SELECT avatar_media_id FROM accounts WHERE avatar_media_id IS NOT NULL
                    UNION ALL SELECT avatar_media_id FROM chats WHERE avatar_media_id IS NOT NULL
                    UNION ALL SELECT avatar_media_id FROM participants WHERE avatar_media_id IS NOT NULL
                    UNION ALL SELECT media_id FROM stickers WHERE media_id IS NOT NULL GROUP BY media_id
                    HAVING count(DISTINCT remote_id)>1 OR count(remote_id)<count(*)")?;
                let protected=protected.query_map([],|r|r.get::<_,String>(0))?.collect::<Result<HashSet<_>,_>>()?;
                rotations.retain(|_,id|!protected.contains(id));
            }
            let mut media_ids=HashMap::new();
            let mut recent_pack=None;
            let mut incoming = Vec::with_capacity(packs.len());
            let mut seen = HashSet::new();
            for p in packs {
                if p.kind == StickerPackKind::Saved || !seen.insert((p.kind, p.remote_set_id.clone())) {
                    return Err(StoreError::InvalidValue {
                        field: "account sticker pack",
                        value: p.kind.as_str().into(),
                    });
                }
                let id: String = tx
                    .query_row(
                        "SELECT pack_id FROM sticker_packs WHERE account_id=? AND kind=? AND remote_set_id IS ?",
                        params![account_id, p.kind, p.remote_set_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                stale.remove(&id);
                tx.execute(
                    "INSERT INTO sticker_packs(pack_id,account_id,kind,remote_set_id,short_name,title,position,remote_hash)
                    VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(pack_id) DO UPDATE SET
                    short_name=excluded.short_name,title=excluded.title,position=excluded.position,remote_hash=excluded.remote_hash
                    WHERE (short_name,title,position,remote_hash) IS NOT
                    (excluded.short_name,excluded.title,excluded.position,excluded.remote_hash)",
                    params![id, account_id, p.kind, p.remote_set_id, p.short_name, p.title, p.position, p.remote_hash],
                )?;
                if p.kind==StickerPackKind::TelegramRecent {recent_pack=Some(id.clone());}
                let mut documents = HashSet::new();
                for (position, mut s) in p.stickers.into_iter().enumerate() {
                    if !documents.insert(s.remote_id.clone()) {
                        continue;
                    }
                    if let Some(refs)=&mut media{
                        if let Some(next)=refs.remove(&s.remote_id){
                            if next.account_id!=account_id || next.remote_ref.is_empty(){
                                return Err(StoreError::InvalidValue{field:"sticker media",value:s.remote_id});
                            }
                            if let Some(old)=rotations.remove(&s.remote_id){
                                tx.prepare_cached("UPDATE media SET remote_ref=?1 WHERE media_id=?2 AND account_id=?3
                                    AND NOT EXISTS(SELECT 1 FROM media WHERE account_id=?3 AND remote_ref=?1)")?
                                    .execute(params![next.remote_ref,old,account_id])?;
                            }
                            media_ids.insert(s.remote_id.clone(),crate::media::upsert_media_cached(&tx,&next)?);
                        }
                        s.media_id=Some(media_ids.get(&s.remote_id).ok_or(StoreError::NotFound("sticker media"))?.clone());
                    }
                    let existing = previous.get_mut(&s.remote_id).and_then(|entries| {
                        let i = entries.iter().position(|(pack, _)| pack == &id)?;
                        Some(entries.swap_remove(i).1)
                    });
                    incoming.push((id.clone(), position, s, existing));
                }
            }
            let mut write = tx.prepare(
                "INSERT INTO stickers(sticker_id,pack_id,position,remote_id,emoji,format,width,height,native_ref,native_account_id,media_id,created_at)
                VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(sticker_id) DO UPDATE SET
                pack_id=excluded.pack_id,position=excluded.position,emoji=excluded.emoji,format=excluded.format,
                width=excluded.width,height=excluded.height,native_ref=excluded.native_ref,media_id=excluded.media_id
                WHERE (pack_id,position,emoji,format,width,height,native_ref,media_id) IS NOT
                (excluded.pack_id,excluded.position,excluded.emoji,excluded.format,excluded.width,excluded.height,excluded.native_ref,excluded.media_id)",
            )?;
            let mut recent=Vec::new();
            let now = now_ms();
            for (pack, position, s, existing) in incoming {
                let id = existing
                    .or_else(|| previous.get_mut(&s.remote_id)?.pop().map(|(_, id)| id))
                    .unwrap_or_else(|| Uuid::new_v4().to_string());
                if recent_pack.as_ref()==Some(&pack){recent.push(id.clone());}
                write.execute(params![
                    id,
                    pack,
                    position as i64,
                    s.remote_id,
                    s.emoji,
                    s.format,
                    s.width,
                    s.height,
                    s.native_ref,
                    account_id,
                    s.media_id,
                    now
                ])?;
            }
            drop(write);
            let mut paths=HashSet::new();
            let mut delete = tx.prepare("DELETE FROM stickers WHERE sticker_id=? RETURNING animated_path,still_path")?;
            for (_, id) in previous.into_values().flatten() {
                let removed:[Option<String>;2]=delete.query_row([id],|r|Ok([r.get(0)?,r.get(1)?]))?;
                paths.extend(removed.into_iter().flatten());
            }
            drop(delete);
            for id in stale {
                tx.execute("DELETE FROM sticker_packs WHERE pack_id=?", [id])?;
            }
            if media.is_some(){seed_recent(&tx,&recent,now)?;}
            if !paths.is_empty(){
                let mut live=tx.prepare("SELECT animated_path,still_path,file_path FROM stickers WHERE animated_path IS NOT NULL OR still_path IS NOT NULL OR file_path IS NOT NULL")?;
                let mut rows=live.query([])?;
                while let Some(r)=rows.next()?{
                    for i in 0..3 {if let Some(path)=r.get::<_,Option<String>>(i)?{paths.remove(&path);}}
                }
            }
            tx.commit()?;
            Ok(paths.into_iter().collect())
        })
        .await
    }

    pub async fn sticker_library(&self) -> Result<Vec<StickerPackRecord>, StoreError> {
        self.with_read_conn(|c| {
            let mut q = c.prepare(
                "SELECT s.*,p.pack_id AS pid,p.account_id,p.kind,p.remote_set_id,p.short_name,p.title,p.position AS pos,p.remote_hash
                FROM sticker_packs p LEFT JOIN stickers s ON s.pack_id=p.pack_id
                WHERE p.kind!='telegram_recent'
                ORDER BY CASE p.kind WHEN 'saved' THEN 0 WHEN 'telegram_favourites' THEN 1 ELSE 2 END,p.position,p.pack_id,s.position",
            )?;
            let mut rows = q.query([])?;
            let mut packs = Vec::<StickerPackRecord>::new();
            while let Some(r) = rows.next()? {
                let id: String = r.get("pid")?;
                if packs.last().is_none_or(|p| p.pack_id != id) {
                    packs.push(StickerPackRecord {
                        pack_id: id,
                        account_id: r.get("account_id")?,
                        kind: r.get("kind")?,
                        remote_set_id: r.get("remote_set_id")?,
                        short_name: r.get("short_name")?,
                        title: r.get("title")?,
                        position: r.get("pos")?,
                        remote_hash: r.get("remote_hash")?,
                        stickers: vec![],
                    });
                }
                if r.get_ref(0)? != rusqlite::types::ValueRef::Null {
                    packs.last_mut().expect("pack inserted above").stickers.push(sticker(r)?);
                }
            }
            Ok(packs)
        })
        .await
    }

    pub async fn get_sticker(&self, sticker_id: &str) -> Result<Option<StickerRecord>, StoreError> {
        let id = sticker_id.to_owned();
        self.with_read_conn(move |c| {
            Ok(
                c.query_row("SELECT * FROM stickers WHERE sticker_id=?", [id], sticker)
                    .optional()?,
            )
        })
        .await
    }

    pub async fn delete_sticker(
        &self,
        sticker_id: &str,
    ) -> Result<Option<StickerRecord>, StoreError> {
        let id = sticker_id.to_owned();
        self.with_conn(move |c| {
            Ok(c.query_row(
                "DELETE FROM stickers WHERE sticker_id=? RETURNING *",
                [id],
                sticker,
            )
            .optional()?)
        })
        .await
    }

    pub async fn set_sticker_conversion(
        &self,
        sticker_id: &str,
        animated_path: Option<&str>,
        still_path: &str,
    ) -> Result<(), StoreError> {
        let id = sticker_id.to_owned();
        let animated = animated_path.map(str::to_owned);
        let still = still_path.to_owned();
        self.with_conn(move |c| {
            if c.execute(
                "UPDATE stickers SET animated_path=?,still_path=? WHERE sticker_id=?",
                params![animated, still, id],
            )? == 0
            {
                return Err(StoreError::NotFound("sticker"));
            }
            Ok(())
        })
        .await
    }

    pub async fn recent_stickers(&self, limit: u32) -> Result<Vec<StickerRecord>, StoreError> {
        self.with_read_conn(move |c| {
            Ok(
                c.prepare("SELECT s.* FROM sticker_recent r JOIN stickers s USING(sticker_id) ORDER BY used_at DESC,r.rowid DESC LIMIT ?")?
                    .query_map([limit], sticker)?
                    .collect::<Result<_, _>>()?,
            )
        })
        .await
    }

    pub async fn touch_recent_sticker(&self, sticker_id: &str, at: i64) -> Result<(), StoreError> {
        let id = sticker_id.to_owned();
        self.with_conn(move |c| {
            let tx = c.transaction()?;
            tx.execute(
                "INSERT OR REPLACE INTO sticker_recent(sticker_id,used_at)
                SELECT sticker_id,?2 FROM stickers WHERE sticker_id=?1
                AND NOT EXISTS(SELECT 1 FROM sticker_recent WHERE sticker_id=?1 AND used_at>?2)",
                params![id, at],
            )?;
            tx.execute(
                "DELETE FROM sticker_recent WHERE rowid IN
                (SELECT rowid FROM sticker_recent ORDER BY used_at DESC,rowid DESC LIMIT -1 OFFSET 20)",
                [],
            )?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn seed_recent_if_empty(
        &self,
        sticker_ids: &[String],
        at: i64,
    ) -> Result<(), StoreError> {
        let ids = sticker_ids.to_owned();
        self.with_conn(move |c| {
            let tx = c.transaction()?;
            seed_recent(&tx, &ids, at)?;
            tx.commit()?;
            Ok(())
        })
        .await
    }

    pub async fn insert_saved_sticker(
        &self,
        sticker: NewSavedSticker,
    ) -> Result<String, StoreError> {
        self.with_conn(move |c| {
            let tx = c.transaction()?;
            tx.execute("INSERT OR IGNORE INTO sticker_packs(pack_id,kind,title,position) VALUES('saved','saved','Saved',0)", [])?;
            if let Some(id) = tx
                .query_row("SELECT sticker_id FROM stickers WHERE pack_id='saved' AND file_path=?", [&sticker.file_path], |r| r.get(0))
                .optional()?
            {
                return Ok(id);
            }
            let id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO stickers(sticker_id,pack_id,position,emoji,format,native_ref,native_account_id,catalogue_id,file_path,width,height,created_at)
                VALUES(?,'saved',(SELECT COALESCE(MAX(position)+1,0) FROM stickers WHERE pack_id='saved'),?,?,?,?,?,?,?,?,?)",
                params![
                    id,
                    sticker.emoji,
                    sticker.format,
                    sticker.native_ref,
                    sticker.native_account_id,
                    sticker.catalogue_id,
                    sticker.file_path,
                    sticker.width,
                    sticker.height,
                    now_ms()
                ],
            )?;
            tx.commit()?;
            Ok(id)
        })
        .await
    }

    pub async fn forget_account_stickers(
        &self,
        account_id: &str,
    ) -> Result<Vec<String>, StoreError> {
        let account = account_id.to_owned();
        self.with_conn(move |c| {
            let tx = c.transaction()?;
            let paths = tx
                .prepare(
                    "WITH owned AS (SELECT animated_path,still_path FROM stickers JOIN sticker_packs USING(pack_id) WHERE account_id=?)
                SELECT animated_path FROM owned WHERE animated_path IS NOT NULL UNION SELECT still_path FROM owned WHERE still_path IS NOT NULL",
                )?
                .query_map([&account], |r| r.get(0))?
                .collect::<Result<Vec<_>, _>>()?;
            tx.execute(
                "UPDATE stickers SET native_ref=NULL,native_account_id=NULL WHERE native_account_id=? AND pack_id IN (SELECT pack_id FROM sticker_packs WHERE kind='saved')",
                [&account],
            )?;
            tx.execute("DELETE FROM sticker_packs WHERE account_id=?", [account])?;
            tx.commit()?;
            Ok(paths)
        })
        .await
    }
}
#[cfg(test)]
mod tests {
    use crate::*;

    async fn store() -> Store {
        let db = Store::open_in_memory([1; 32]).unwrap();
        db.insert_account(NewAccount {
            account_id: Some("a".into()),
            network: Network::Telegram,
            remote_user_id: None,
            display_name: None,
            state: AccountState::Active,
        })
        .await
        .unwrap();
        db
    }

    fn pack(kind: StickerPackKind, n: u32) -> NewStickerPack {
        NewStickerPack {
            kind,
            remote_set_id: (kind == StickerPackKind::TelegramSet).then(|| "set".into()),
            short_name: None,
            title: "Copper".into(),
            position: 0,
            remote_hash: None,
            stickers: (1..=n)
                .map(|i| NewPackSticker {
                    remote_id: format!("d{i}"),
                    native_ref: format!("ref{i}"),
                    media_id: None,
                    format: StickerFormat::Video,
                    width: None,
                    height: None,
                    emoji: None,
                })
                .collect(),
        }
    }

    async fn sync(db: &Store, n: u32) -> Vec<StickerRecord> {
        db.replace_account_sticker_packs("a", vec![pack(StickerPackKind::TelegramSet, n)])
            .await
            .unwrap();
        db.sticker_library().await.unwrap().remove(0).stickers
    }

    fn saved() -> NewSavedSticker {
        NewSavedSticker {
            native_ref: Some("ref".into()),
            native_account_id: Some("a".into()),
            catalogue_id: None,
            file_path: "saved.webp".into(),
            emoji: None,
            width: None,
            height: None,
            format: StickerFormat::Static,
        }
    }

    #[test]
    fn migration_0010_applies_and_keeps_checksums() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        assert_eq!(migrate(&mut conn).unwrap(), 10);
        assert_eq!(migrate(&mut conn).unwrap(), 10);
        let mut stmt = conn.prepare("PRAGMA table_info(stickers)").unwrap();
        assert!(
            stmt.query_map([], |r| r.get::<_, String>(1))
                .unwrap()
                .any(|row| row.unwrap() == "animated_path")
        );
    }

    #[tokio::test]
    async fn resync_keeps_conversions() {
        let db = store().await;
        let id = &sync(&db, 1).await[0].sticker_id;
        db.set_sticker_conversion(id, Some("animated"), "still")
            .await
            .unwrap();
        let mut next = pack(StickerPackKind::TelegramSet, 1);
        next.remote_set_id = Some("new".into());
        next.stickers[0].native_ref = "fresh".into();
        db.replace_account_sticker_packs("a", vec![next])
            .await
            .unwrap();
        let row = db.get_sticker(id).await.unwrap().unwrap();
        assert_eq!(row.native_ref.as_deref(), Some("fresh"));
        assert_eq!(row.animated_path.as_deref(), Some("animated"));
        assert_eq!(row.still_path.as_deref(), Some("still"));
    }

    async fn recent_count(db: &Store) -> i64 {
        db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM sticker_recent", [], |r| r.get(0))?))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn resync_drops_missing_and_cascades_recent() {
        let db = store().await;
        let id = &sync(&db, 2).await[1].sticker_id;
        db.touch_recent_sticker(id, 10).await.unwrap();
        assert_eq!(recent_count(&db).await, 1);
        sync(&db, 1).await;
        assert_eq!(recent_count(&db).await, 0);
        assert!(db.recent_stickers(20).await.unwrap().is_empty());
        assert!(db.get_sticker(id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn recent_is_capped_at_20() {
        let db = store().await;
        let rows = sync(&db, 25).await;
        let ids: Vec<_> = rows.iter().map(|s| s.sticker_id.clone()).collect();
        db.seed_recent_if_empty(&ids, 100).await.unwrap();
        assert_eq!(db.recent_stickers(50).await.unwrap(), rows[..20]);
        for (i, id) in ids.iter().enumerate() {
            db.touch_recent_sticker(id, 200 + i as i64).await.unwrap();
        }
        db.seed_recent_if_empty(&ids, 300).await.unwrap();
        assert_eq!(
            db.recent_stickers(50).await.unwrap(),
            rows.into_iter().rev().take(20).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn library_order_is_saved_favourites_sets() {
        use StickerPackKind::*;
        let db = store().await;
        let id = db.insert_saved_sticker(saved()).await.unwrap();
        let packs = vec![
            pack(TelegramSet, 1),
            pack(TelegramRecent, 1),
            pack(TelegramFavourites, 1),
        ];
        for _ in 0..2 {
            db.replace_account_sticker_packs("a", packs.clone())
                .await
                .unwrap();
            let library = db.sticker_library().await.unwrap();
            assert_eq!(
                library.iter().map(|p| p.kind).collect::<Vec<_>>(),
                [Saved, TelegramFavourites, TelegramSet]
            );
            assert!(library.iter().all(|p| p.stickers.len() == 1));
        }
        assert_eq!(
            db.delete_sticker(&id)
                .await
                .unwrap()
                .unwrap()
                .file_path
                .as_deref(),
            Some("saved.webp")
        );
        assert!(db.delete_sticker(&id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn forget_account_keeps_saved_and_clears_native_ref() {
        let db = store().await;
        let pack_id = &sync(&db, 1).await[0].sticker_id;
        db.set_sticker_conversion(pack_id, Some("animated"), "still")
            .await
            .unwrap();
        let id = db.insert_saved_sticker(saved()).await.unwrap();
        db.set_sticker_conversion(&id, None, "keep").await.unwrap();
        let mut paths = db.forget_account_stickers("a").await.unwrap();
        assert!(db.forget_account_stickers("a").await.unwrap().is_empty());
        paths.sort();
        assert_eq!(paths, ["animated", "still"]);
        db.delete_account("a").await.unwrap();
        let row = db.get_sticker(&id).await.unwrap().unwrap();
        assert_eq!(row.native_ref, None);
        assert_eq!(row.native_account_id, None);
        assert_eq!(row.file_path.as_deref(), Some("saved.webp"));
        assert!(db.get_sticker(pack_id).await.unwrap().is_none());
    }
    use std::time::Instant;

    #[tokio::test]
    async fn large_resync_is_atomic_and_idempotent() {
        let db = store().await;
        let packs = (0..200)
            .map(|p| {
                let mut x = pack(StickerPackKind::TelegramSet, 120);
                x.remote_set_id = Some(format!("set-{p}"));
                x.position = p;
                for st in &mut x.stickers {
                    st.remote_id = format!("{p}-{}", st.remote_id);
                }
                x
            })
            .collect::<Vec<_>>();
        let start = Instant::now();
        db.replace_account_sticker_packs("a", packs.clone())
            .await
            .unwrap();
        let elapsed = start.elapsed();
        eprintln!("sync {elapsed:?}");
        assert!(elapsed.as_secs_f32() < 2.0);
        let start = Instant::now();
        let before = db.sticker_library().await.unwrap();
        eprintln!("library {:?}", start.elapsed());
        assert_eq!(before.len(), 200);
        assert!(before.iter().all(|p| p.stickers.len() == 120));
        let changes = db.with_conn(|c| Ok(c.total_changes())).await.unwrap();
        db.replace_account_sticker_packs("a", packs).await.unwrap();
        assert_eq!(
            changes,
            db.with_conn(|c| Ok(c.total_changes())).await.unwrap()
        );
        assert_eq!(before, db.sticker_library().await.unwrap());
    }

    #[tokio::test]
    async fn unicode_pack_data_round_trips() {
        let db = store().await;
        let mut p = pack(StickerPackKind::TelegramSet, 1);
        p.title = "א combining\u{301}\u{200d}".repeat(100);
        p.stickers[0].emoji = Some("😀א\u{301}\u{200d}".repeat(100));
        db.replace_account_sticker_packs("a", vec![p.clone()])
            .await
            .unwrap();
        let got = db.sticker_library().await.unwrap();
        assert_eq!(got[0].title, p.title);
        assert_eq!(got[0].stickers[0].emoji, p.stickers[0].emoji);
    }

    #[tokio::test]

    async fn duplicate_file_and_empty_emoji() {
        let db = store().await;
        let mut st = saved();
        st.emoji = Some(String::new());
        let id = db.insert_saved_sticker(st.clone()).await.unwrap();
        assert_eq!(id, db.insert_saved_sticker(st).await.unwrap());
        assert_eq!(
            db.get_sticker(&id).await.unwrap().unwrap().emoji.as_deref(),
            Some("")
        );
        assert_eq!(db.sticker_library().await.unwrap()[0].stickers.len(), 1);
    }
    #[tokio::test]
    async fn account_cascade_and_empty_forget() {
        let db = store().await;
        assert!(
            db.with_conn(|c| Ok(c.query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))?))
                .await
                .unwrap()
        );
        for _ in 0..2 {
            assert!(db.forget_account_stickers("a").await.unwrap().is_empty());
        }
        let remote = &sync(&db, 1).await[0].sticker_id;
        let id = db.insert_saved_sticker(saved()).await.unwrap();
        db.delete_account("a").await.unwrap();
        assert!(db.get_sticker(remote).await.unwrap().is_none());
        assert_eq!(
            db.get_sticker(&id)
                .await
                .unwrap()
                .unwrap()
                .native_account_id,
            None
        );
        assert_eq!(db.sticker_library().await.unwrap().len(), 1);
    }
    #[tokio::test]
    async fn removal_and_touch_in_either_order() {
        let db = store().await;
        for order in 0..3 {
            let id = &sync(&db, 1).await[0].sticker_id;
            let remove = db.replace_account_sticker_packs("a", vec![]);
            let touch = db.touch_recent_sticker(id, 10);
            match order {
                0 => {
                    touch.await.unwrap();
                    remove.await.unwrap();
                }
                1 => {
                    remove.await.unwrap();
                    touch.await.unwrap();
                }
                _ => {
                    let (a, b) = tokio::join!(remove, touch);
                    a.unwrap();
                    b.unwrap();
                }
            }
            assert_eq!(recent_count(&db).await, 0);
        }
    }
    #[tokio::test]
    async fn failed_sync_rolls_back_prior_packs() {
        let db = store().await;
        sync(&db, 2).await;
        let before = db.sticker_library().await.unwrap();
        db.with_conn(|c| Ok(c.execute_batch("CREATE TEMP TRIGGER fail BEFORE INSERT ON sticker_packs WHEN NEW.title='fail' BEGIN SELECT RAISE(ABORT,'failure'); END;")?))
            .await
            .unwrap();
        let mut bad = pack(StickerPackKind::TelegramFavourites, 1);
        bad.title = "fail".into();
        let mut first = pack(StickerPackKind::TelegramSet, 1);
        first.title = "updated".into();
        assert!(
            db.replace_account_sticker_packs("a", vec![first, bad])
                .await
                .is_err()
        );
        assert_eq!(before, db.sticker_library().await.unwrap());
    }

    fn media(remote_ref: &str) -> NewMedia {
        NewMedia {
            account_id: "a".into(),
            remote_ref: remote_ref.into(),
            mime: Some("image/webp".into()),
            size_bytes: None,
            width: None,
            height: None,
            duration_ms: None,
            file_name: None,
            thumbnail_ref: None,
            thumbnail_mime: None,
            catalogue_sticker_id: None,
        }
    }

    #[tokio::test]
    async fn sync_rolls_back_media_packs_and_recent_on_seed_failure() {
        let db = store().await;
        let old = sync(&db, 1).await;
        db.with_conn(|c|Ok(c.execute_batch("CREATE TEMP TRIGGER fail_seed BEFORE INSERT ON sticker_recent BEGIN SELECT RAISE(ABORT,'seed failed'); END;")?)).await.unwrap();
        let recent = pack(StickerPackKind::TelegramRecent, 1);
        let err = db
            .sync_sticker_packs("a", vec![recent], [("d1".into(), media("new"))].into())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("seed failed"));
        assert_eq!(db.sticker_library().await.unwrap()[0].stickers, old);
        assert!(db.media_ids_for_account("a").await.unwrap().is_empty());
        assert_eq!(recent_count(&db).await, 0);
    }

    #[tokio::test]
    async fn sync_rotates_only_unambiguous_media_and_returns_removed_paths() {
        let db = store().await;
        let mut set = pack(StickerPackKind::TelegramSet, 2);
        set.short_name = Some("copper".into());
        let mut recent = pack(StickerPackKind::TelegramRecent, 2);
        recent.stickers.reverse();
        let packs = vec![set, recent];
        let mut refs = std::collections::HashMap::from([
            ("d1".to_owned(), media("first")),
            ("d2".to_owned(), media("second")),
        ]);
        db.sync_sticker_packs("a", packs.clone(), refs.clone())
            .await
            .unwrap();
        let library = db.sticker_library().await.unwrap();
        let first = &library[0].stickers[0];
        let id = first.media_id.as_deref().unwrap();
        assert_eq!(
            db.sticker_set_short_name(&first.pack_id)
                .await
                .unwrap()
                .as_deref(),
            Some("copper")
        );
        let rows = db.recent_stickers(20).await.unwrap();
        assert_eq!(rows[0].remote_id.as_deref(), Some("d2"));
        assert_eq!(rows[1].media_id, first.media_id);
        assert_eq!(db.media_ids_for_account("a").await.unwrap().len(), 2);
        db.set_media_local_path(id, Some("cache".into()), None, None)
            .await
            .unwrap();
        db.set_sticker_conversion(&first.sticker_id, Some("animated"), "still")
            .await
            .unwrap();
        refs.insert("d1".into(), media("rotated"));
        assert!(
            db.sync_sticker_packs("a", packs.clone(), refs.clone())
                .await
                .unwrap()
                .is_empty()
        );
        let row = db.get_media(id).await.unwrap().unwrap();
        assert_eq!(row.remote_ref, "rotated");
        assert_eq!(row.local_path.as_deref(), Some("cache"));
        let occupied = db.insert_media(media("occupied")).await.unwrap();
        refs.insert("d1".into(), media("occupied"));
        db.sync_sticker_packs("a", packs, refs).await.unwrap();
        assert_eq!(
            db.get_sticker(&first.sticker_id)
                .await
                .unwrap()
                .unwrap()
                .media_id,
            Some(occupied)
        );
        assert_eq!(
            db.get_media(id).await.unwrap().unwrap().remote_ref,
            "rotated"
        );
        let mut removed = db
            .sync_sticker_packs("a", vec![], Default::default())
            .await
            .unwrap();
        removed.sort();
        assert_eq!(removed, ["animated", "still"]);
        assert_eq!(recent_count(&db).await, 0);
        assert_eq!(
            db.sticker_set_short_name(&first.pack_id).await.unwrap(),
            None
        );
    }
}
