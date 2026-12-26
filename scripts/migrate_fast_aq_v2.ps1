# Fast A&Q V2 additive migration. Run with all MADAR writers stopped.
[CmdletBinding()]
param(
    [string]$Database = 'core',
    [string]$DbHost = '127.0.0.1',
    [ValidateRange(1,65535)][int]$Port = 3306,
    [string]$User = 'root',
    [string]$MysqlExe = 'mysql.exe',
    [switch]$ConfirmStopped
)
$ErrorActionPreference = 'Stop'
if (-not $ConfirmStopped) { throw 'Stop all MADAR services and database writers, take a backup, then pass -ConfirmStopped.' }
if ($Database -notmatch '^[A-Za-z0-9_]+$') { throw 'Invalid database name.' }
$client = (Get-Command $MysqlExe -CommandType Application -ErrorAction Stop).Source
$oldPassword = [Environment]::GetEnvironmentVariable('MYSQL_PWD','Process')
$secure = Read-Host "MySQL password for $User" -AsSecureString
$ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
try {
    $env:MYSQL_PWD = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
    function Invoke-Sql([string]$Sql) {
        $output = & $client --protocol=TCP "--host=$DbHost" "--port=$Port" "--user=$User" "--database=$Database" --default-character-set=utf8mb4 --batch --skip-column-names --raw "--execute=$Sql"
        if ($LASTEXITCODE -ne 0) { throw "MySQL command failed (exit $LASTEXITCODE). Inspect schema before retrying." }
        return $output
    }
    $version = [string](Invoke-Sql 'SELECT VERSION()')
    if ($version -notmatch '^8\.0\.') { throw "Expected MySQL 8.0; found $version." }
    $engine = [string](Invoke-Sql "SELECT ENGINE FROM information_schema.TABLES WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='fast_aq_entries'")
    if ($engine -ne 'InnoDB') { throw 'Existing InnoDB fast_aq_entries table required.' }
    $id = [string](Invoke-Sql "SELECT CONCAT(COLUMN_TYPE,'|',CHARACTER_SET_NAME,'|',COLLATION_NAME,'|',COLUMN_KEY) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='fast_aq_entries' AND COLUMN_NAME='id'")
    $parts = $id.Split('|')
    if ($parts.Count -ne 4 -or $parts[0] -ne 'char(36)' -or $parts[3] -ne 'PRI' -or $parts[1] -notmatch '^[A-Za-z0-9_]+$' -or $parts[2] -notmatch '^[A-Za-z0-9_]+$') { throw 'Unexpected parent ID definition.' }
    $charset = $parts[1]; $collation = $parts[2]
    $before = [uint64](Invoke-Sql 'SELECT COUNT(*) FROM fast_aq_entries')
    Write-Host "MySQL $version; existing rows: $before"
    $columns = [ordered]@{
        category = @('VARCHAR(255) NULL','varchar(255)','YES','<NULL>')
        keywords = @('JSON NULL','json','YES','<NULL>')
        source_reference = @('TEXT NULL','text','YES','<NULL>')
        alt_questions = @('JSON NULL','json','YES','<NULL>')
        is_active = @('BOOLEAN NOT NULL DEFAULT FALSE','tinyint(1)','NO','0')
        revision = @('BIGINT UNSIGNED NOT NULL DEFAULT 0','bigint unsigned','NO','0')
    }
    foreach ($name in $columns.Keys) {
        $spec = $columns[$name]
        $query = "SELECT CONCAT(COLUMN_TYPE,'|',IS_NULLABLE,'|',COALESCE(COLUMN_DEFAULT,'<NULL>')) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='fast_aq_entries' AND COLUMN_NAME='$name'"
        $actual = [string](Invoke-Sql $query)
        if (-not $actual) {
            Invoke-Sql "ALTER TABLE fast_aq_entries ADD COLUMN $name $($spec[0])"
            $actual = [string](Invoke-Sql $query)
        }
        $expected = "$($spec[1])|$($spec[2])|$($spec[3])"
        if ($actual -ne $expected) { throw "Unexpected definition for $name : $actual (expected $expected). No automatic replacement." }
        Write-Host "$name : $actual"
    }
    Invoke-Sql @"
CREATE TABLE IF NOT EXISTS fast_aq_entry_vectors (
    entry_id CHAR(36) CHARACTER SET $charset COLLATE $collation NOT NULL,
    entry_revision BIGINT UNSIGNED NOT NULL,
    model_key CHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    dim INT UNSIGNED NOT NULL,
    vector LONGBLOB NOT NULL,
    fingerprint CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL,
    PRIMARY KEY (entry_id, entry_revision, model_key),
    CONSTRAINT fk_fast_aq_entry_vectors_entry FOREIGN KEY (entry_id)
        REFERENCES fast_aq_entries(id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4
"@
    $vectorColumns = @(Invoke-Sql "SELECT CONCAT(COLUMN_NAME,'|',COLUMN_TYPE,'|',IS_NULLABLE) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='fast_aq_entry_vectors' ORDER BY ORDINAL_POSITION")
    $expectedColumns = @('entry_id|char(36)|NO','entry_revision|bigint unsigned|NO','model_key|char(128)|NO','dim|int unsigned|NO','vector|longblob|NO','fingerprint|char(64)|NO')
    if (($vectorColumns -join ';') -ne ($expectedColumns -join ';')) { throw 'Unexpected vector table columns.' }
    $pk = [string](Invoke-Sql "SELECT GROUP_CONCAT(COLUMN_NAME ORDER BY SEQ_IN_INDEX) FROM information_schema.STATISTICS WHERE TABLE_SCHEMA=DATABASE() AND TABLE_NAME='fast_aq_entry_vectors' AND INDEX_NAME='PRIMARY'")
    if ($pk -ne 'entry_id,entry_revision,model_key') { throw 'Unexpected vector primary key.' }
    $fk = [string](Invoke-Sql "SELECT COUNT(*) FROM information_schema.KEY_COLUMN_USAGE k JOIN information_schema.REFERENTIAL_CONSTRAINTS r ON r.CONSTRAINT_SCHEMA=k.CONSTRAINT_SCHEMA AND r.CONSTRAINT_NAME=k.CONSTRAINT_NAME AND r.TABLE_NAME=k.TABLE_NAME WHERE k.TABLE_SCHEMA=DATABASE() AND k.TABLE_NAME='fast_aq_entry_vectors' AND k.COLUMN_NAME='entry_id' AND k.REFERENCED_TABLE_SCHEMA=DATABASE() AND k.REFERENCED_TABLE_NAME='fast_aq_entries' AND k.REFERENCED_COLUMN_NAME='id' AND r.DELETE_RULE='CASCADE'")
    if ($fk -ne '1') { throw 'Expected cascading entry foreign key not found.' }
    $after = [uint64](Invoke-Sql 'SELECT COUNT(*) FROM fast_aq_entries')
    if ($before -ne $after) { throw "Row count changed: $before -> $after. Keep services stopped and investigate." }
    Write-Host '--- Final schema ---'
    Invoke-Sql 'SHOW FULL COLUMNS FROM fast_aq_entries'
    Invoke-Sql 'SHOW CREATE TABLE fast_aq_entry_vectors'
    Write-Host "Rows before: $before; rows after: $after"
    Write-Host 'SUCCESS: additive schema migration verified; row counts match.'
    Write-Host 'No UPDATE or DELETE was issued. Row counts alone are not a content checksum.'
    Write-Host 'Rust CRUD, vector backfill and revision/cache integration are separate pending steps.'
} finally {
    [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr)
    $secure.Dispose()
    [Environment]::SetEnvironmentVariable('MYSQL_PWD',$oldPassword,'Process')
}
