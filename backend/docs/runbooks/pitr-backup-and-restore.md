# STT-BE PostgreSQL PITR Backup and Restore Runbook

## Recovery Objectives (Blueprint v1.1)

- **RPO:** <= 5 minutes via continuous PostgreSQL Write-Ahead Log (WAL) archiving (`archive_mode = on`) to private object storage.
- **RTO:** <= 30 minutes for automated primary database replacement or point-in-time recovery.

## Continuous Backup Baseline

1. Daily encrypted physical base backups via `pg_basebackup` (or `pgBackRest` stanza `stt-be-prod`).
2. Continuous WAL segment shipping every 60 seconds (`archive_timeout = 60`).
3. Verify nightly restore checksum integrity in an isolated staging database before pruning aged snapshots.

## Point-in-Time Recovery (PITR) Procedure

1. Freeze write traffic or scale `stt-be-api` and `stt-be-worker` replicas to `0` (`MAINTENANCE_MODE=1`).
2. Identify the target recovery timestamp `RECOVERY_TARGET_TIME` (`YYYY-MM-DD HH:MM:SS+00`) from audit logs or incident timeline.
3. Restore the latest base backup preceding `RECOVERY_TARGET_TIME` onto a clean data directory (`pgdata_restore`).
4. Configure PostgreSQL recovery parameters:
   ```ini
   restore_command = 'pgbackrest --stanza=stt-be-prod archive-get %f "%p"'
   recovery_target_time = '2026-11-17 12:00:00+00'
   recovery_target_action = 'promote'
   ```
5. Start PostgreSQL and wait until promotion completes (`SELECT NOT pg_is_in_recovery();`).
6. Validate schema and tenant invariants:
   - Run `sqlx migrate info` against the restored database (`0001`..`0004` applied).
   - Check orphan/quota consistency (`organizations.used_quota_bytes >= 0`) and `outbox_events` backlog.
7. Run the reconciler (`MaintenanceJobHandler`) to clean any incomplete multipart uploads orphaned before the recovery point.
8. Restore application traffic (`stt-be-api` `/health/ready` == 200) and start `stt-be-worker`.

## Quarterly DR Drill Checklist

- Measure restore wall-clock time against the 30-minute RTO SLA.
- Verify backup encryption key rotation does not break historic base backups within the retention window.
- Record drill timestamps and any migration/script gaps in the operations log.
