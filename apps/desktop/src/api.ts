import { Channel, invoke } from "@tauri-apps/api/core";
import { tableFromIPC } from "apache-arrow";
import type { ContextRequest, ContextVerdict } from "./agents/context";
import type { DiagramAnswer } from "./agents/diagram";
import type { Verdict, WriteRequest } from "./agents/writes";
import type { ProposedEdits } from "./grid/edit/proposed";

export type DriverKind =
  | "postgres"
  | "mysql"
  | "sqlite"
  | "duckdb"
  | "sqlserver"
  | "clickhouse"
  | "libsql"
  | "mongo"
  | "redis"
  | "elasticsearch"
  | "cassandra"
  | "snowflake"
  | "bigquery"
  | "databricks"
  | "trino"
  | "adbc"
  | "oracle"
  | "db2"
  | "odbc"
  /** A driver of an installed WebAssembly plugin, its id in `options.plugin`. */
  | "plugin";

/** Speaks mongosh instead of SQL (MongoDB): no SQL completion, formatter, linter or data editor. */
export const isMongo = (driver: DriverKind) => driver === "mongo";

/** Speaks Redis commands instead of SQL, one per line; its key types are virtual tables. */
export const isRedis = (driver: DriverKind) => driver === "redis";

/** Speaks Elasticsearch or OpenSearch requests (a console's `GET /index/_search` and a JSON
 *  body), and SQL among them; its indices are tables and their documents the rows. */
export const isSearch = (driver: DriverKind) => driver === "elasticsearch";

/** Speaks CQL (Cassandra, ScyllaDB): SQL-like, but with no joins, no `OFFSET`, no transactions
 *  and a primary key that is the way to every row; its keyspaces are the schemas. */
export const isCassandra = (driver: DriverKind) => driver === "cassandra";

/** Speaks no SQL of the kind the SQL tools read (MongoDB, Redis, Elasticsearch, Cassandra): no
 *  SQL completion, formatter, linter, query builder, ER diagram, table editor, schema tools or
 *  SQL import. */
export const isNoSql = (driver: DriverKind) =>
  isMongo(driver) || isRedis(driver) || isSearch(driver) || isCassandra(driver);

/** Runs in-process on a local file (SQLite, DuckDB): no server, host, user or password. */
export const isEmbedded = (driver: DriverKind) => driver === "sqlite" || driver === "duckdb";
export type SslMode = "disable" | "prefer" | "require" | "verify-ca" | "verify-full";

export interface SavedConnection {
  id: string;
  name: string;
  driver: DriverKind;
  host: string;
  port: number | null;
  database: string;
  user: string;
  ssl_mode: SslMode;
  ssl_root_cert: string | null;
  /** Certificate and key presented to servers that authenticate clients by certificate. */
  ssl_client_cert?: string | null;
  ssl_client_key?: string | null;
  save_password: boolean;
  /** A shell command printing the password, run at each connection. */
  password_command?: string | null;
  /** Looks the password up in `.pgpass`. */
  pgpass?: boolean;
  /** A network profile whose SSH tunnel and SSL settings replace the connection's own. */
  network_profile?: string | null;
  /** Default schema, time zone and bootstrap statements, run after every connect. */
  init?: SavedInit;
  read_only: boolean;
  /** With a database named, the navigator lists the server's other databases too. */
  show_all_databases?: boolean;
  /** What the app does not do with the connection's data; see `platypus_store::Restrictions`. */
  restrictions?: Restrictions;
  color: string | null;
  /** Production asks before changes and starts in manual commit. */
  connection_type?: ConnectionType | null;
  /** What external agents (MCP, the CLI) may do; production and read-only connections
   *  never let them write. */
  agent_access?: AgentAccess;
  /** What agents read of the values of sensitive columns; left out, masked. */
  agent_values?: "masked" | "shown";
  /** What a connection holds agents to, beyond the fixed caps; a limit left out is not set. */
  agent_limits?: AgentLimits;
  /** JSON in a text column: indented in the value panel (the default), or as written. */
  text_json?: "format" | "plain";
  /** How the form enters the address, as it was left: the host fields or one URL. */
  connect_by?: "host" | "url";
  /** The SSH server the connection goes through. */
  ssh?: SavedSsh | null;
  /** Logical keys set by the user for tables without a primary key. */
  virtual_keys?: VirtualKey[];
  /** What a driver needs beyond the common fields, e.g. Snowflake's `warehouse`. */
  options?: Record<string, string>;
}

export type ConnectionType = "dev" | "test" | "prod";

/** A snapshot of the rows an UPDATE or DELETE was about to change. */
export interface SnapshotMeta {
  id: string;
  connection_id: string;
  connection: string;
  database: string | null;
  verb: "UPDATE" | "DELETE";
  table: string;
  statement: string;
  rows: number;
  /** Milliseconds since the epoch. */
  taken_at: number;
}

type SnapshotOutcome =
  | { kind: "taken"; snapshot: SnapshotMeta }
  | { kind: "unsupported" }
  | { kind: "too_many"; limit: number }
  | { kind: "no_key" };

export interface Restrictions {
  /** Its data goes neither to files nor to other databases, nor to agents. */
  no_export?: boolean;
  /** Its rows change only by SQL: no data editor, imports or generated rows. */
  no_data_editing?: boolean;
}

/** Whether the connection's data stays in it: no exports, dumps or copies elsewhere. */
/** A file a cell holds. */
export interface CellFile {
  /** `PDF` */
  name: string;
  /** `pdf`, without the dot. */
  ext: string;
  mime: string;
  /** Bytes of the file (decoded, for a text cell). */
  size: number;
  /** A text cell that holds the file coded: saving decodes it. */
  coded: boolean;
}

/** What saving a run of files did. */
interface SavedFiles {
  written: number;
  /** Cells that held no file. */
  skipped: number;
  failed: number;
  errors: string[];
}

export const keepsDataIn = (c: SavedConnection) => !!c.restrictions?.no_export;

/** Whether the app's editor and dialogs write no rows to the connection (SQL may). */
export const takesNoRows = (c: SavedConnection) => c.read_only || !!c.restrictions?.no_data_editing;

export type AgentAccess = "off" | "read_only" | "read_write";

/** Where the logs are, and the report of the crash that ended the last run. */
export interface DiagnosticsInfo {
  log_dir: string | null;
  crash: string | null;
}

/** The app's executable, which agents start with `--mcp`, and the commands that register it. */
export interface AgentSetup {
  mcp_path: string;
  /** `claude mcp add …` for Claude Code. */
  claude_command: string;
  /** The `[mcp_servers.platypus]` table of Codex's `config.toml`. */
  codex_config: string;
}

/** The bridge agents reach the open app through (Settings › Agents). */
export interface BridgeStatus {
  enabled: boolean;
  port: number;
  /** The MCP endpoint, while the bridge runs. */
  url: string | null;
  token: string;
  /** Why it does not run, e.g. the port is taken. */
  error: string | null;
}

/** An agent connected to the bridge. */
export interface ConnectedAgent {
  session: string;
  agent: string;
}

/** Why agents cannot open a connection their access lets them use: it asks for its password
 *  at each connection, or its password is behind the master password. */
export type AgentBlocker = "asks_password" | "locked";

/** An agent registration that still starts `platypus-mcp`, the server earlier versions
 *  installed beside the app. */
export interface StaleRegistration {
  agent: "Claude Code" | "Codex";
  name: string;
  command: string;
  /** The project folder of a Claude Code registration local to a project. */
  project: string | null;
}

export interface SavedInit {
  schema: string | null;
  time_zone: string | null;
  /** A script, split into statements when connecting. */
  statements: string;
}

/** Whether saved passwords are in the file encrypted with a master password. */
export interface VaultStatus {
  enabled: boolean;
  /** The master password was entered in this run of the app. */
  unlocked: boolean;
}

/** An SSH tunnel and SSL settings shared by several connections. */
export interface NetworkProfile {
  id: string;
  name: string;
  ssl_mode: SslMode;
  ssl_root_cert: string | null;
  ssl_client_cert: string | null;
  ssl_client_key: string | null;
  ssh: SavedSsh | null;
}

export type SshAuthKind = "password" | "key" | "agent";

/** An SSH server; its password or key passphrase is in the keychain under `secret_id`. */
export interface SavedSsh {
  host: string;
  port: number;
  user: string;
  auth: SshAuthKind;
  key_path: string | null;
  secret_id: string;
  /** A jump host to reach this server through. */
  jump: SavedSsh | null;
}

/** SSH passwords or passphrases typed in a form, by `secret_id`. */
export type SshSecrets = Record<string, PasswordInput>;

export type ImportSource = "platypus" | "dbeaver" | "datagrip" | "pgadmin" | "pg_service";

/** What `exportConnections` writes to a `.platypusconn` file. */
interface ExportRequest {
  /** Ids of the connections. */
  connections: string[];
  /** Keeps the projects and folders the connections are in. */
  projects: boolean;
  /** Encrypts the file; at least 8 characters. */
  password: string | null;
  /** Puts the saved passwords in the file; only with a password. */
  credentials: boolean;
}

export interface ImportFile {
  source: ImportSource;
  path: string;
}

/** Columns that identify a table's rows, set by the user instead of a primary key. */
export interface VirtualKey {
  schema: string;
  table: string;
  columns: string[];
}

export type PasswordInput =
  | { action: "keep" }
  | { action: "set"; value: string }
  | { action: "clear" };

export interface ServerInfo {
  product: string;
  version: string;
  encrypted: boolean;
}

/** Optional driver features; see `platypus_core::Capabilities`. */
export interface Capabilities {
  transactions: boolean;
  cancel: boolean;
  explain: boolean;
  object_ddl: boolean;
  multiple_databases: boolean;
  metadata_search: boolean;
  server_sessions: boolean;
  cancel_server_queries: boolean;
  /** The costliest statements and the use of tables and indexes of the admin tab. */
  server_statistics: boolean;
  /** What "Maintenance" runs on a table; empty for none. */
  maintenance: Maintenance[];
  /** The users, roles and privileges of the server can be read and changed. */
  security: boolean;
  /** The driver loads rows natively (PostgreSQL `COPY`, MySQL `LOAD DATA LOCAL`). */
  bulk_load: boolean;
  /** The admin tab's list of the server's configuration parameters. */
  server_parameters: boolean;
  /** The admin tab's dashboard of the server's load. */
  server_metrics: boolean;
  /** Routines can be debugged step by step (PL/pgSQL), where the server has the debugger. */
  debugger: boolean;
  /** The databases of the server can be listed with their attributes and created, altered and dropped. */
  database_admin: boolean;
}

/** Whether a database can debug routines now; see `platypus_core::DebugAvailability`. */
export type DebugAvailability = "ready" | "missing_extension" | "not_loaded" | "not_installed";

export type ParameterMode = "in" | "out" | "inout" | "variadic" | "table";

export interface DebugParameter {
  name: string | null;
  type_name: string;
  mode: ParameterMode;
  has_default: boolean;
}

/** A routine to debug; see `platypus_core::DebugRoutine`. */
export interface DebugRoutine {
  id: string;
  schema: string;
  name: string;
  signature: string;
  language: string;
  procedure: boolean;
  returns: string | null;
  parameters: DebugParameter[];
  /** Why it cannot be debugged; `null` when it can. */
  refusal: string | null;
}

export interface DebugInfo {
  availability: DebugAvailability;
  routine: DebugRoutine;
}

/** The value of an input parameter of a debugged call. */
export type DebugArgument = { kind: "value"; value: string } | { kind: "null" } | { kind: "default" };

export type DebugStep = "into" | "over" | "continue";

export interface DebugPosition {
  routine: string;
  name: string;
  /** Of the routine's source, from 1. */
  line: number;
}

export interface DebugFrame {
  level: number;
  position: DebugPosition;
  arguments: string;
}

export interface DebugVariable {
  name: string;
  kind: "argument" | "local";
  line: number;
  type_name: string;
  value: string;
  constant: boolean;
  not_null: boolean;
}

export interface DebugOutcome {
  columns: string[];
  rows: (string | null)[][];
  truncated: boolean;
  error: string | null;
  messages: string[];
  aborted: boolean;
}

/** Where a debugged call is; see `platypus_core::DebugState`. */
export type DebugState =
  | { state: "running" }
  | { state: "stopped"; position: DebugPosition }
  | { state: "finished"; outcome: DebugOutcome };

export interface DebugStarted {
  debug_id: number;
  routine: DebugRoutine;
  source: string;
  state: DebugState;
}

/** The `debug-state` event: a debugged call changed state. */
export interface DebugStateEvent {
  debug_id: number;
  state: DebugState;
}

/** A session of the server; see `platypus_core::ServerSession`. */
export interface ServerSession {
  id: string;
  user: string | null;
  database: string | null;
  client: string | null;
  application: string | null;
  state: string | null;
  started: string | null;
  query: string | null;
  /** Seconds the statement has run; `null` when none runs. */
  query_seconds: number | null;
  wait: string | null;
  blocked_by: string[];
  /** The session that asked (the navigator's). */
  current: boolean;
}

/** A lock held or waited for; see `platypus_core::ServerLock`. */
export interface ServerLock {
  session: string;
  kind: string;
  object: string | null;
  mode: string;
  granted: boolean;
}

export type EndSession = "cancel" | "terminate";

/** A statement the server has run, summed over its runs; see `platypus_core::ServerQuery`. */
export interface ServerQuery {
  query: string;
  /** One run with its values (MySQL 8), which can be explained as it is. */
  sample: string | null;
  database: string | null;
  user: string | null;
  calls: number;
  total_seconds: number;
  mean_seconds: number;
  max_seconds: number | null;
  rows: number | null;
}

/** How a table or an index has been used; see `platypus_core::ObjectStatistics`. */
export interface ObjectStatistics {
  schema: string;
  name: string;
  kind: "table" | "index";
  /** The table of an index. */
  table: string | null;
  size_bytes: number | null;
  rows: number | null;
  dead_rows: number | null;
  free_bytes: number | null;
  full_scans: number | null;
  index_scans: number | null;
  last_vacuum: string | null;
  last_analyze: string | null;
  /** A unique or primary key index. */
  unique: boolean;
}

/** A configuration parameter of the server; see `platypus_core::ServerParameter`. */
export interface ServerParameter {
  name: string;
  value: string | null;
  unit: string | null;
  default: string | null;
  /** The value differs from the default. */
  changed: boolean;
  source: string | null;
  /** When a change takes effect (PostgreSQL's context), or the scope of the setting. */
  context: string | null;
  description: string | null;
  min: string | null;
  max: string | null;
  pending_restart: boolean;
  /** A statement that sets it to its current value; `null` when it cannot be set. */
  statement: string | null;
}

/** One figure of a metrics snapshot, or why the server gave none. */
export interface Metric {
  value: number | null;
  unavailable: string | null;
}

/** One database of the server and its size on disk. */
export interface DatabaseSize {
  name: string;
  bytes: number;
}

/** A link of the server's replication; see `platypus_core::ReplicationRow`. */
export interface ReplicationRow {
  role: "standby" | "primary" | "group" | "table";
  name: string | null;
  state: string | null;
  lag_seconds: number | null;
  lag_bytes: number | null;
  detail: string | null;
}

/** A snapshot of the server's load; see `platypus_core::ServerMetrics`. */
export interface ServerMetrics {
  connections_active: Metric;
  connections_idle: Metric;
  connections_max: Metric;
  uptime_seconds: Metric;
  /** Counter since the start. */
  transactions: Metric;
  /** Counter since the start. */
  statements: Metric;
  /** Counter since the start. */
  cache_hits: Metric;
  /** Counter since the start. */
  cache_reads: Metric;
  databases: DatabaseSize[];
  databases_unavailable: string | null;
  replication: ReplicationRow[];
  replication_unavailable: string | null;
}

/** A backup's or restore's progress and outcome; see `commands::backup::BackupEvent`. */
export type BackupEvent =
  | { kind: "progress"; step: string; done: number; total: number | null; bytes: boolean }
  | { kind: "finished"; bytes: number; elapsed_ms: number; output: string }
  | { kind: "failed"; message: string; output: string };

/** PostgreSQL's custom archive or SQL; MySQL writes SQL either way. */
export type BackupFormat = "custom" | "plain";

interface BackupRequest {
  path: string;
  format: BackupFormat;
  schema?: string | null;
  structure_only: boolean;
}

interface RestoreRequest {
  path: string;
  /** Drops the archive's objects before creating them again (`pg_restore --clean`). */
  clean: boolean;
  /** The user has seen the client commands of a SQL file (`\!`, `system`…) and runs them.
   *  Without it a file with any fails with `client_commands`, its lines as the message. */
  allow_client_commands?: boolean;
}

/** The formats of a scheduled export. */
export type ScheduleExportFormat = "csv" | "json" | "parquet" | "xlsx";

/** What a scheduled task does; see `scheduler::plan::Task`. */
export type ScheduleTask =
  | { kind: "script"; path: string }
  | { kind: "export"; sql: string; format: ScheduleExportFormat }
  | { kind: "backup"; format: BackupFormat; schema?: string | null }
  | { kind: "profile"; profile_id: string }
  | { kind: "snapshot"; schema: string }
  | { kind: "compare"; compare_id: string };

/** How often a task runs; days of the week are 1 (Monday) to 7. */
export type ScheduleRepeat = { every: "hour" } | { every: "day" } | { every: "week"; days: number[] } | { every: "month"; day: number };

/** A snapshot of a schema's structure in the schema history, without its tables; see `SnapshotMeta`. */
export interface SchemaSnapshot {
  id: number;
  connection_id: string;
  database: string | null;
  schema: string;
  driver: string;
  /** UTC, RFC 3339. */
  taken_at: string;
  label: string | null;
  how: "manual" | "scheduled";
  tables: number;
  hash: string;
}

/** What `takeSchemaSnapshot` did: `unchanged` when the schema is as in the latest snapshot, which is returned. */
interface SnapshotTaken {
  unchanged: boolean;
  snapshot: SchemaSnapshot;
}

export type SchemaChangeKind =
  | "table_added"
  | "table_dropped"
  | "column_added"
  | "column_dropped"
  | "column_type_changed"
  | "column_nullability_changed"
  | "column_default_changed"
  | "column_changed"
  | "index_added"
  | "index_dropped"
  | "foreign_key_added"
  | "foreign_key_dropped"
  | "constraint_added"
  | "constraint_dropped"
  | "comment_changed";

/** One change to a table; `item` is the column, index, key or constraint it is about. */
export interface SchemaChange {
  table: string;
  kind: SchemaChangeKind;
  item: string | null;
  from: string | null;
  to: string | null;
}

/** What a snapshot is compared with: another snapshot, or the schema now through a session. */
type SnapshotDiffTarget = { kind: "snapshot"; id: number } | { kind: "live"; session_id: number };

/** The changes from one state of a schema to another and the script that makes them. */
export interface SchemaDiff {
  changes: SchemaChange[];
  sql: string;
  warnings: string[];
}

/** A scheduled task; see `scheduler::plan::Schedule`. */
export interface Schedule {
  id: string;
  name: string;
  enabled: boolean;
  connection_id: string;
  database: string | null;
  task: ScheduleTask;
  repeat: ScheduleRepeat;
  /** `HH:MM`, in `timezone` (empty: the system's). */
  time: string;
  timezone: string;
  folder: string | null;
  /** Files kept in the folder, the newest; 0 keeps all. */
  keep: number;
  retries: number;
  retry_minutes: number;
}

export interface ScheduleRun {
  started: string;
  finished: string;
  ok: boolean;
  message: string;
  file: string | null;
  attempt: number;
  manual: boolean;
}

/** A task with when it runs next and its last runs, the newest first. */
export interface ScheduleView extends Schedule {
  next: string | null;
  runs: ScheduleRun[];
  running: boolean;
}

/** Whether a principal logs in or only groups privileges; see `platypus_core::PrincipalKind`. */
export type PrincipalKind = "user" | "role";

/** A yes/no attribute of a user or role; see `platypus_core::PrincipalFlag`. */
export type PrincipalFlag =
  | "login"
  | "superuser"
  | "create_db"
  | "create_role"
  | "inherit"
  | "replication"
  | "bypass_rls"
  | "locked"
  | "password_expired";

/** A user or role of the server; see `platypus_core::Principal`. */
export interface Principal {
  name: string;
  /** The host of a MySQL account. */
  host: string | null;
  kind: PrincipalKind;
  flags: PrincipalFlag[];
  connection_limit: number | null;
  valid_until: string | null;
  authentication: string | null;
  /** SQL Server: the login the user is mapped to. */
  login?: string | null;
  member_of: string[];
}

export type GrantKind = "server" | "database" | "schema" | "table" | "column" | "routine";

/** A privilege given to a principal; see `platypus_core::PrivilegeGrant`. */
export interface PrivilegeGrant {
  kind: GrantKind;
  schema: string | null;
  object: string | null;
  column: string | null;
  privilege: string;
  grantable: boolean;
}

export interface Grantee {
  name: string;
  host?: string | null;
}

/** What a grant or revoke is on; see `platypus_core::GrantTarget`. */
export type GrantTarget =
  | { kind: "server" }
  | { kind: "database"; name: string }
  | { kind: "schema"; name: string }
  | { kind: "table"; schema: string; name: string }
  | { kind: "all_tables"; schema: string }
  | { kind: "all_routines"; schema: string };

export type TargetClass = GrantTarget["kind"];

/** A user or role to create or alter; see `platypus_core::PrincipalSpec`. */
export interface PrincipalSpec {
  name: string;
  host?: string | null;
  kind: PrincipalKind;
  flags_on?: PrincipalFlag[];
  flags_off?: PrincipalFlag[];
  /** `-1` removes the limit; `null` leaves it. */
  connection_limit?: number | null;
  /** Empty removes the date; `null` leaves it. */
  valid_until?: string | null;
  /** Never shown: previews and the query log mask it. */
  password?: string | null;
  rename_to?: string | null;
  /** SQL Server: the login of the user, needed for a password or lock change. */
  login?: string | null;
}

export interface DropOptions {
  reassign_to?: string | null;
  drop_owned?: boolean;
  drop_login?: boolean;
  /** The login to drop with `drop_login`. */
  login?: string | null;
}

/** A change to the users, roles and privileges of the server; see
 *  `platypus_core::SecurityChange`. */
export type SecurityChange =
  | { change: "create"; spec: PrincipalSpec }
  | { change: "alter"; spec: PrincipalSpec }
  | { change: "drop"; name: string; host?: string | null; kind: PrincipalKind; options: DropOptions }
  | {
      change: "privileges";
      action: "grant" | "revoke";
      grantees: Grantee[];
      target: GrantTarget;
      privileges: string[];
      grant_option: boolean;
      cascade: boolean;
    }
  | { change: "membership"; action: "grant" | "revoke"; role: string; members: Grantee[]; admin_option: boolean };

/** One database of the server, as the manager lists it; see `platypus_core::DatabaseInfo`. */
export interface DatabaseInfo {
  name: string;
  owner?: string | null;
  encoding?: string | null;
  collation?: string | null;
  size_bytes?: number | null;
  connections?: number | null;
  connection_limit?: number | null;
  comment?: string | null;
  /** A database the server needs: listed, never dropped. */
  system: boolean;
  /** The one the session is connected to: it cannot be dropped from itself. */
  current: boolean;
}

/** A database to create or alter; see `platypus_core::DatabaseSpec`. */
export interface DatabaseSpec {
  name: string;
  owner?: string | null;
  encoding?: string | null;
  collation?: string | null;
  template?: string | null;
  /** `-1` removes the limit. */
  connection_limit?: number | null;
  comment?: string | null;
  rename_to?: string | null;
}

/** A change to the databases of a server; see `platypus_core::DatabaseChange`. */
export type DatabaseChange =
  | { change: "create"; spec: DatabaseSpec }
  | { change: "alter"; spec: DatabaseSpec }
  | { change: "drop"; name: string; force: boolean };

/** What the form of a database takes on this server. */
export interface DatabaseOptions {
  owner: boolean;
  encoding: boolean;
  collation: boolean;
  template: boolean;
  connection_limit: boolean;
  comment: boolean;
  rename: boolean;
  force_drop: boolean;
  /** A database can be created as a copy of another. */
  copy: boolean;
}

/** What the form of a database offers: its attributes, and the privileges on each kind of
 *  object (a kind with none cannot be granted on). */
export interface SecurityOptions {
  flags: PrincipalFlag[];
  /** False on a server without roles (MySQL before 8.0). */
  roles: boolean;
  targets: { target: TargetClass; privileges: string[] }[];
}

/** The upkeep of a table; see `platypus_core::Maintenance`. */
export type Maintenance = "vacuum" | "analyze" | "reindex" | "optimize" | "check";

/** One step of a query plan; see `platypus_core::PlanNode`. Rows and times are per loop. */
export interface PlanNode {
  operation: string;
  detail: string | null;
  cost: number | null;
  rows: number | null;
  actual_rows: number | null;
  actual_ms: number | null;
  loops: number | null;
  /** The step's own cost, without its children's. */
  self_cost: number | null;
  /** With analyze, the milliseconds spent in the step itself over all its loops. */
  self_ms: number | null;
  /** Set when the step is a filtered full scan of a table. */
  full_scan: FullScan | null;
  properties: [string, string][];
  children: PlanNode[];
}

/** A step that reads a whole table to keep the rows matching `filter`. */
export interface FullScan {
  table: string;
  filter: string;
  /** Over all loops; without analyze an estimate, which PostgreSQL does not give. */
  rows_read: number | null;
}

export interface Explain {
  format: "json" | "text";
  /** The plan as the server returned it. */
  plan: string;
  root: PlanNode;
  analyzed: boolean;
  /** Filtered full scans of large tables, where an index may help. */
  suggestions: FullScan[];
}

/** Whose plan a pasted document is; see `commands/explain.rs`. */
export type PlanSource = "postgres" | "mysql" | "sqlite" | "sqlserver";

/** A plan read from a document, and whose it was taken to be. */
export interface ReadPlan {
  explain: Explain;
  source: PlanSource;
}

/** A request the app sent to a database; see `querylog.rs`. */
export interface LogEntry {
  id: number;
  rev: number;
  connection: string;
  kind: "query" | "metadata" | "transaction";
  text: string;
  /** Milliseconds since the Unix epoch. */
  started_at: number;
  elapsed_ms: number | null;
  /** Until the server's first answer to a statement: its work plus the network. */
  first_ms: number | null;
  /** The connection's last keep-alive round trip: about the network's share. */
  network_ms: number | null;
  rows: number | null;
  status: "running" | "fetching" | "done" | "closed" | "failed";
  error: string | null;
}

export interface CommandError {
  kind: string;
  message: string;
  code: string | null;
  detail: string | null;
  hint: string | null;
  position: number | null;
}

/** A driver downloaded from the driver registry. */
export interface InstalledDriver {
  /** Its name in the registry, e.g. `snowflake`. */
  name: string;
  title: string;
  version: string;
  license: string;
  library: string;
}

/** A driver package the registry offers for this platform. */
export interface DriverPackage {
  name: string;
  title: string;
  version: string;
  license: string;
  url: string;
  sha256: string | null;
}

export interface DriverStatus {
  installed: InstalledDriver | null;
  /** `null` when the registry cannot be reached, with `error` saying why. */
  package: DriverPackage | null;
  error: string | null;
}

/** An installed version of a downloaded driver; one per driver is the one connections use. */
export interface InstalledDriverVersion extends InstalledDriver {
  active: boolean;
}

/** The versions of a downloaded driver: on disk, and in the registry for this platform. */
export interface DriverVersions {
  /** Newest first. */
  installed: InstalledDriverVersion[];
  /** Newest first; empty when the registry cannot be reached, with `error` saying why. */
  available: DriverPackage[];
  error: string | null;
}

/** A newer version in the registry than the active one installed. */
export interface DriverUpdate {
  name: string;
  /** The version in use now. */
  installed: string;
  package: DriverPackage;
}

export interface DriverUpdateCheck {
  /** `false` when the check was not forced and ran less than a day ago. */
  checked: boolean;
  updates: DriverUpdate[];
  error: string | null;
}

/** What a connection answered to the compatibility probe after a driver changed version. */
interface ConnectionProbe {
  product: string;
  version: string;
  schemas: number;
}

type DriverInstallEvent = { kind: "progress"; done: number; total: number | null };

/** The databases whose driver is downloaded when needed (ADBC). */
export const DOWNLOADED_DRIVERS: readonly DriverKind[] = ["snowflake", "bigquery", "databricks", "trino"];

/** The databases reached through an ADBC driver, where every statement commits by itself. */
export const ADBC_DRIVERS: readonly DriverKind[] = [...DOWNLOADED_DRIVERS, "adbc"];

/** The databases whose vendor library the app installs: Oracle Instant Client, IBM's ODBC driver, DuckDB. */
export const VENDOR_DRIVERS: readonly DriverKind[] = ["oracle", "db2", "duckdb"];

/** A vendor's client library, as the app would download it here. */
export interface VendorPackage {
  name: string;
  title: string;
  version: string;
  license: string;
  license_url: string;
  /** The vendor's download page. */
  vendor_url: string;
  archives: { url: string; sha256: string; size: number }[];
  library: string;
  /** Registers an ODBC driver with the system, which Windows asks administrator rights for. */
  register: { path: string; args: string[] } | null;
  unregister: { path: string; args: string[] } | null;
}

export interface VendorStatus {
  /** `null` where the app installs nothing on this system. */
  package: VendorPackage | null;
  installed: InstalledDriver | null;
  /** The ODBC driver the system has for the database (Db2), wherever it came from. */
  system_driver: string | null;
  ready: boolean;
}

type VendorInstallEvent = { kind: "progress"; done: number; total: number | null } | { kind: "registering" };

/** The ODBC drivers and data sources (DSNs) of the system. */
export interface OdbcSystem {
  /** Whether this build reaches ODBC drivers (Windows). */
  available: boolean;
  drivers: { name: string; path: string | null }[];
  data_sources: { name: string; driver: string }[];
}

/** What a quick filter on a result column names in the WHERE: the column it shows, as SQL; or
 *  none, for a computed column or one of `*` whose table cannot be told. */
export type FilterTarget = { kind: "column"; sql: string } | { kind: "computed" } | { kind: "ambiguous" };

export interface ColumnInfo {
  name: string;
  db_type: string;
  numeric: boolean;
  /** Bytes, shown as hex. */
  binary: boolean;
}

export type QueryEvent =
  | { type: "started"; columns: ColumnInfo[]; elapsed_ms: number }
  | { type: "progress"; rows: number; fetching: boolean }
  | { type: "finished"; rows: number; elapsed_ms: number; complete: boolean; stopped: boolean; more: boolean }
  | { type: "affected"; rows: number; elapsed_ms: number }
  | { type: "failed"; error: CommandError }
  /** The statement's next result (a T-SQL batch, a MySQL CALL): the events after this one are
   *  about job `job_id`. */
  | { type: "next"; job_id: number }
  /** What the server said meanwhile: notices, PRINT, warnings. */
  | { type: "messages"; lines: string[] };

export interface UnfilteredTable {
  schema: string | null;
  name: string;
  /** `UPDATE`, `DELETE`, `TRUNCATE`, or mongosh's `updateMany`, `deleteMany`. */
  verb: string;
  /** SQL Server's `TOP (n)`: up to that many rows the database picks, not every one. */
  limited: boolean;
}

/** Offsets are UTF-16 code units, like JavaScript string indices. */
export interface StatementSpan {
  start: number;
  end: number;
  read_only: boolean;
  /** `command` is a client command such as `@set x = 1`, run by the app. */
  kind: "query" | "dml" | "ddl" | "other" | "command";
  /** The tables an UPDATE or DELETE without WHERE, or a TRUNCATE, changes in every row:
   *  several for `TRUNCATE a, b` or a SQL Server batch. */
  unfiltered: UnfilteredTable[];
  /** `:name`, `?` and `${name}` placeholders, in the same units as `start`. */
  parameters: ParameterSpan[];
}

export interface ParameterSpan {
  /** `named` and `positional` take literals, `variable` (`${name}`) text as typed. */
  kind: "named" | "positional" | "variable";
  /** Empty for `?`. */
  name: string;
  start: number;
  end: number;
}

/** What the linter found in the editor's SQL; offsets in UTF-16 units. */
interface SqlLint {
  issues: { kind: "select_star" | "join_without_condition"; from: number; to: number }[];
  statements: {
    /** `name` is `null` for subqueries, functions and common table expressions. */
    tables: { alias: string; schema: string | null; name: string | null }[];
    columns: { qualifier: string; column: string; from: number; to: number }[];
  }[];
}

/** A saved script or folder, by its path relative to the project's scripts folder. */
export interface ScriptEntry {
  path: string;
  folder: boolean;
  connection: string | null;
}

// Group O: Git for the saved scripts

export interface GitBranch {
  /** `null` when HEAD is detached. */
  name: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  has_commits: boolean;
}

/** A changed script; `badge` is M odified, A dded, D eleted, R enamed, ? untracked, U nmerged. */
export interface GitFileStatus {
  path: string;
  orig_path: string | null;
  badge: "M" | "A" | "D" | "R" | "?" | "U";
}

export interface GitStatus {
  /** False when the scripts folder is not a repository yet. */
  is_repo: boolean;
  branch: GitBranch;
  files: GitFileStatus[];
  /** A merge stopped on conflicts and waits to be resolved or aborted. */
  merging: boolean;
}

export type GitPullOutcome =
  | { kind: "up_to_date" | "fast_forwarded" | "merged" | "diverged" }
  | { kind: "conflicts"; files: string[] };

interface GitDiffLine {
  kind: "context" | "added" | "removed";
  old_no: number | null;
  new_no: number | null;
  text: string;
}

export interface GitHunk {
  header: string;
  lines: GitDiffLine[];
}

export interface GitFileDiff {
  binary: boolean;
  hunks: GitHunk[];
}

/** The author of commits, set in the repository when Git has none. */
export interface GitIdentity {
  name: string;
  email: string;
}

// Group O: encrypted folder sync and shared team projects

/** A change found on both sides of the sync, as the Sync page lists it. */
export interface SyncConflict {
  at: number;
  /** `script`, `connection`, `setting`, `project`… */
  what: string;
  name: string;
  /** `first_sync`: the item differed at this computer's first sync, and the synced version won. */
  kind: "both_edited" | "deleted_and_edited" | "first_sync";
  /** The name of the copy that keeps the other version, when there is one. */
  copy: string | null;
  machine: string;
  /** For `first_sync` without a copy: the value this computer had (a setting's). */
  replaced?: string | null;
}

export interface SyncStatus {
  folder: string | null;
  has_passphrase: boolean;
  interval_minutes: number;
  on_start: boolean;
  last_sync: number | null;
  machine: string;
  conflicts: SyncConflict[];
}

export interface SyncReport {
  /** Items taken into this computer. */
  applied: number;
  /** Whether the file in the folder was written. */
  written: boolean;
  skipped: number;
  conflicts: SyncConflict[];
  at: number;
}

/** What reading a shared project's folder found. */
export interface SharedNotice {
  project: string;
  name: string;
  kind: "changed" | "missing" | "invalid";
  added: number;
  removed: number;
  changed: number;
  /** Connections the file now sends to another server: their saved credentials were forgotten. */
  retargeted: number;
  /** Connections whose safety settings the file loosened: this computer's stricter ones were kept. */
  kept_stricter: number;
  /** Connections whose new `${env:…}` references were held (`$${…}`): read as written until
   *  the user edits them. */
  held_references: number;
  message: string | null;
}

/** An edit made outside the app that gives agents more than the user approved: agents do
 *  not get it until the user accepts it. */
export type AgentPolicyChange =
  | { kind: "access"; id: string; name: string; from: AgentAccess; to: AgentAccess }
  | { kind: "confirm_writes" }
  | { kind: "unfiltered" }
  | { kind: "values_shown"; id: string; name: string }
  | { kind: "agent_limits"; id: string; name: string }
  | { kind: "masking_rules"; by: "name" | "type"; patterns: string[] }
  | { kind: "sensitive_marks"; id: string; name: string; count: number; columns: string[] }
  | { kind: "masking_lost" };

/** The limits of a connection for agents; each can only tighten the fixed caps. */
export interface AgentLimits {
  max_rows?: number;
  max_bytes?: number;
  timeout_seconds?: number;
  calls_per_minute?: number;
  max_estimated_rows?: number;
  max_plan_cost?: number;
}

interface OpenedShared {
  workspace: Workspace;
  project: string;
}

export interface ScriptList {
  /** The project's scripts folder, absolute. */
  root: string;
  entries: ScriptEntry[];
}

/** A saved dashboard file, by name; `modified` in milliseconds since the Unix epoch. */
export interface DashboardEntry {
  name: string;
  modified: number;
}

interface CliOutput {
  command: string;
  status: number | null;
  output: string;
  elapsed_ms: number;
}

export interface SqlAnalysis {
  statements: StatementSpan[];
  at_cursor: number | null;
  /** Statements a script sends together (T-SQL batches up to GO), as `first..end` indices
   *  into `statements`, run `repeat` times (`GO 3`); empty when each runs alone. */
  batches: { first: number; end: number; repeat: number }[];
}

export type HistoryStatus = "ok" | "error" | "cancelled";

/** A call an agent made to one of the MCP server's tools. */
export interface AgentCall {
  id: number;
  /** The server's run it belongs to. */
  session: string;
  agent: string;
  tool: string;
  connection: string | null;
  /** The arguments, as JSON text. */
  arguments: string;
  /** Unix epoch milliseconds. */
  started_at: number;
  duration_ms: number;
  status: HistoryStatus;
  error: string | null;
}

export interface AgentCallQuery {
  text: string | null;
  session: string | null;
  status: HistoryStatus | null;
  before_id: number | null;
  limit: number;
}

/** A run of the MCP server, with how many calls it answered. */
export interface AgentSession {
  session: string;
  agent: string;
  first_at: number;
  last_at: number;
  calls: number;
  errors: number;
}

/** The figures of a group of calls in the agent report; a figure is null when the calls were
 *  made before the log recorded it. */
interface AgentReportFigures {
  first_at: number;
  last_at: number;
  calls: number;
  /** Calls recorded with the figures that can be null; fewer than `calls` for an old log. */
  measured: number;
  tables_read: number | null;
  rows_returned: number | null;
  changes_allowed: number | null;
  changes_refused: number | null;
  errors: number;
}

export interface AgentReportSession extends AgentReportFigures {
  session: string;
}

/** One agent in the report, with its newest sessions. */
export interface AgentReportAgent extends AgentReportFigures {
  agent: string;
  sessions: AgentReportSession[];
}

export type AgentInstallState = "missing" | "installed" | "different" | "unreadable";

/** An MCP client PlatypusDB can be installed in. */
export interface AgentClient {
  id: string;
  name: string;
  /** Its configuration file. */
  path: string;
  format: "json" | "toml";
  exists: boolean;
  state: AgentInstallState;
  /** The entry to add by hand, in the file's format. */
  snippet: string;
}

/** SQL an agent proposed, to open in an editor tab. */
export interface AgentProposal {
  id: number;
  agent: string;
  connection_id: string;
  title: string | null;
  /** Empty for a proposal of rows to change (`edits`). */
  sql: string;
  /** The rows to change, as JSON from the profile's file: not trusted until
   *  `proposedViewer` checks them against the table. */
  edits: string | null;
  created_at: number;
}

/** A proposal of rows, checked against the table, with the statement that shows the rows to
 *  change; the backend wrote it from the table's catalog. */
interface ProposedViewer {
  sql: string;
  /** The table, qualified and quoted. */
  table: string;
  edits: ProposedEdits;
}

interface InstalledClient {
  path: string;
  backup: string | null;
}

export interface HistoryEntry {
  id: number;
  connection_id: string;
  sql: string;
  /** Unix epoch milliseconds. */
  started_at: number;
  duration_ms: number;
  rows: number | null;
  status: HistoryStatus;
  error: string | null;
  /** The agent that ran it, e.g. `claude-code`; `null` when run in the app. */
  origin: string | null;
}

/** Who ran the statements the history shows: the app, or agents. */
export type HistoryOrigin = "app" | "agent";

export interface SchemaMeta {
  name: string;
  system: boolean;
  current: boolean;
}

export type ObjectKind =
  | "table"
  | "view"
  | "materialized_view"
  | "foreign_table"
  | "sequence"
  | "function"
  | "procedure"
  | "trigger"
  | "type"
  | "domain"
  | "extension"
  | "event"
  | "dictionary"
  | "synonym"
  | "package";

/** A table of one side of a data comparison. */
interface TableRef {
  schema: string;
  name: string;
}

export interface CompareOptions {
  /** A condition both tables are read with. */
  filter: string | null;
  /** A condition for the target when a mapping renames columns: `filter` names the source's. */
  target_filter?: string | null;
  /** Whether the rows only in the target are deleted. */
  delete_missing: boolean;
  /** The source columns the rows are matched by; absent for the primary key or a unique key. */
  key?: string[] | null;
  /** `[source column, target column]` for the columns the target names differently. */
  column_map?: [string, string][] | null;
  /** Source columns left out of the comparison. */
  exclude?: string[];
}

/** What comparing a table of the source schema with its namesake of the target found. */
export interface TableSyncSummary {
  source: string;
  /** `null` when the table is only in the source. */
  target: string | null;
  same: number;
  added: number;
  removed: number;
  changed: number;
  /** Why the table is not compared: over 500,000 rows, no usable key, on one side only. */
  skipped: string | null;
  only_in: "source" | "target" | null;
}

export interface TableStatements {
  table: string;
  statements: string[];
  /** How many of `statements`, from the first, are deletes. */
  deletes: number;
  warnings: string[];
}

/** The statements of the tables chosen, and all of them in the order that keeps the foreign keys. */
export interface SchemaStatements {
  tables: TableStatements[];
  statements: string[];
  /** For each of `statements`, the index in `tables` of the table it belongs to. */
  owners: number[];
}

export interface CellChange {
  column: string;
  source: string | null;
  target: string | null;
}

export interface RowChange {
  change: "added" | "removed" | "changed";
  key: (string | null)[];
  cells: CellChange[];
}

/** The differences between two tables and the script that makes the target like the source. */
export interface DataDiff {
  key: string[];
  columns: string[];
  same: number;
  added: number;
  removed: number;
  changed: number;
  /** The first differences only (200); the counts and the statements cover them all. */
  samples: RowChange[];
  statements: string[];
  warnings: string[];
}

export interface ObjectMeta {
  name: string;
  kind: ObjectKind;
  comment: string | null;
  /** The table of a trigger, or the partitioned table of a partition. */
  parent: string | null;
  /** Estimated rows of a table, from the statistics. */
  rows: number | null;
  /** Bytes on disk of a table with its indexes. */
  size: number | null;
  /** A column that identifies the rows but that `SELECT *` leaves out (CockroachDB's hidden
   *  `rowid`); the data viewer selects it so the rows can be edited. */
  hidden_key?: string | null;
}

export interface MetadataMatch {
  schema: string;
  name: string;
  kind: ObjectKind;
  parent: string | null;
  matched: "name" | "column" | "source";
  column: string | null;
}

/** Rows of a table that hold the searched text, at most `limit`. */
export interface TableHits {
  rows: number;
  limit: number;
  /** The WHERE condition that selects them. */
  condition: string;
}

export interface ColumnMeta {
  name: string;
  data_type: string;
  nullable: boolean;
  default: string | null;
  primary_key: boolean;
  comment: string | null;
  /** Values an enum column accepts; empty for other types. */
  enum_values: string[];
  /** Fields of a composite type, or of an array's composite elements (PostgreSQL). */
  fields: FieldMeta[];
  /** Left out of `SELECT *` by the database (CockroachDB's hidden `rowid`). */
  hidden?: boolean;
}

export interface FieldMeta {
  name: string;
  data_type: string;
}

export interface IndexMeta {
  name: string;
  columns: string[];
  unique: boolean;
  primary: boolean;
  /** Covers only the rows of a condition (`WHERE`). */
  partial: boolean;
  /** Sort order, INCLUDE columns and WHERE predicate, as the database writes them. */
  detail: string | null;
  size: number | null;
}

export interface ForeignKeyMeta {
  name: string;
  columns: string[];
  ref_schema: string;
  ref_table: string;
  ref_columns: string[];
  /** Referential actions and deferral (ON DELETE SET NULL, DEFERRABLE). */
  detail: string | null;
}

export interface ConstraintMeta {
  name: string;
  kind: "primary_key" | "unique" | "check" | "exclusion";
  columns: string[];
  definition: string;
}

/** A foreign key of another table that points at this one. */
export interface TableDetails {
  columns: ColumnMeta[];
  indexes: IndexMeta[];
  foreign_keys: ForeignKeyMeta[];
  constraints: ConstraintMeta[];
  /** Foreign keys of other tables that point at this one. */
  referenced_by: ReferencingKey[];
}

export interface Property {
  name: string;
  value: string;
}

/** An object as the backend identifies it. */
export interface ObjectTarget {
  schema: string;
  name: string;
  kind: ObjectKind;
  parent: string | null;
}

/** The DDL of one object of `objectsDdl`, or why it could not be read. */
export type ObjectDdl = { ddl: string } | { error: string };

/** What to generate SQL for; columns and keys apply to DML. */
export interface GenerateTarget {
  /** `null` for the session's current schema. */
  schema: string | null;
  name: string;
  kind: ObjectKind;
  parent: string | null;
  columns?: string[];
  keys?: string[];
}

export type GenerateRequest =
  | { statement: "select"; limit: number | null }
  | { statement: "insert" | "update" | "delete" | "upsert" | "truncate" }
  | { statement: "drop"; cascade: boolean }
  | { statement: "rename"; new_name: string };

export interface DialectSupport {
  cascade: boolean;
  droppable: ObjectKind[];
  renamable: ObjectKind[];
}

/** A table as the table editor edits it. Each part keeps its name in the database in
 *  `original` (`null` for a new part), so a rename is not taken for a new part. */
/** What the object creation dialog collects (`platypus_schema::ObjectForm`). */
export type ObjectForm =
  | { kind: "view"; name: string; query: string; replace: boolean; materialized: boolean }
  | {
      kind: "sequence";
      name: string;
      start: number | null;
      increment: number | null;
      min: number | null;
      max: number | null;
      cycle: boolean;
      cache: number | null;
    }
  | {
      kind: "function";
      name: string;
      params: { name: string; data_type: string; mode: string | null }[];
      returns: string;
      language: string | null;
      body: string;
      replace: boolean;
    }
  | {
      kind: "trigger";
      name: string;
      table: string;
      timing: "before" | "after" | "instead_of";
      events: ("insert" | "update" | "delete")[];
      for_each_row: boolean;
      when: string | null;
      body: string;
      replace: boolean;
    };

export interface TableDesign {
  name: string;
  columns: ColumnDesign[];
  /** The name of the primary key constraint; its columns are those marked `primary_key`. */
  primary_key_name?: string | null;
  indexes: IndexDesign[];
  foreign_keys: ForeignKeyDesign[];
  /** UNIQUE, CHECK and EXCLUDE constraints. */
  constraints: ConstraintDesign[];
  /** What follows the column list, kept from the database: SQLite's `WITHOUT ROWID`,
   *  PostgreSQL's `PARTITION BY`, ClickHouse's engine clause. */
  options?: string | null;
  /** The table's `CREATE TRIGGER` statements (SQLite), run again when it is rebuilt. */
  triggers?: string[];
  /** The partitions of a partitioned table (PostgreSQL). */
  partitions?: { name: string; bound: string }[];
  /** The user-defined types its columns use (PostgreSQL). */
  types?: { schema: string; name: string; kind: string; body: string }[];
  /** The period and history table of a system-versioned table (SQL Server). */
  system_time?: { start: string; end: string; history: string | null } | null;
  /** The `PERIOD FOR` clauses of a MariaDB table. */
  periods?: { name: string; start: string; end: string }[];
}

/** When a key or constraint is checked: `deferred` for `DEFERRABLE INITIALLY DEFERRED`. */
export type Deferral = "not_deferrable" | "immediate" | "deferred";

export interface ColumnDesign {
  original: string | null;
  name: string;
  data_type: string;
  nullable: boolean;
  /** An SQL expression. */
  default: string | null;
  primary_key: boolean;
  comment: string | null;
  /** Kept from the database, e.g. MySQL's `auto_increment`. */
  extra?: string | null;
  /** `GENERATED ALWAYS AS (…) VIRTUAL` of a generated column, kept from the database. */
  generated?: string | null;
  /** A collation other than the default one, kept from the database. */
  collation?: string | null;
}

export interface IndexDesign {
  original: string | null;
  name: string;
  columns: string[];
  unique: boolean;
  /** Its own `CREATE INDEX` (SQLite), run again while the index is unchanged. */
  sql?: string | null;
  /** Key parts that say more than their column (`lower(name)`, a prefix length, `DESC`); emptied
   *  when the columns are edited. */
  parts?: string[];
  /** A kind other than the default: `brin`, `FULLTEXT`, `CLUSTERED`. */
  method?: string | null;
  /** Columns carried without keying on them (`INCLUDE`). */
  include?: string[];
  /** The condition of a partial index, without `WHERE`. */
  predicate?: string | null;
  /** MySQL's `INVISIBLE`, MariaDB's `IGNORED`. */
  visibility?: string | null;
}

export interface ForeignKeyDesign {
  original: string | null;
  name: string;
  columns: string[];
  ref_schema: string;
  ref_table: string;
  ref_columns: string[];
  /** `null` for NO ACTION. */
  on_delete: string | null;
  on_update: string | null;
  /** Kept from the database: `DEFERRABLE ..`, `MATCH FULL`, SQL Server's `NOCHECK`. */
  deferral?: Deferral;
  match_type?: string | null;
  disabled?: boolean;
}

export interface ConstraintDesign {
  original: string | null;
  name: string;
  kind: "unique" | "check" | "exclusion";
  columns: string[];
  /** The condition of a CHECK, without `CHECK`; what follows `EXCLUDE` in an exclusion. */
  check: string;
  /** Kept from the database: `DEFERRABLE ..`, `NULLS NOT DISTINCT`, SQLite's `ON CONFLICT`,
   *  MySQL's `NOT ENFORCED` and SQL Server's `NOCHECK` (`disabled`). */
  deferral?: Deferral;
  nulls_not_distinct?: boolean;
  on_conflict?: string | null;
  disabled?: boolean;
}

/** The migration tool whose file `schemaChangelog` writes. */
export type ChangelogFormat = "flyway" | "liquibase";

/** The statements that change a table, sent back as is to run them. */
export interface TableScript {
  before: string[];
  statements: string[];
  after: string[];
  transactional: boolean;
  warnings: string[];
}

/** How an object differs between the two schemas of a comparison. */
export type ChangeKind = "new" | "changed" | "gone";

/** One difference found by comparing two schemas: an object created, changed or only in the target. */
export interface ObjectChange {
  /** Stable between calls: `<kind>:<parent>.<name>` or `<kind>:<name>`. */
  id: string;
  kind: "table" | "view" | "materialized_view" | "sequence" | "function" | "procedure" | "trigger";
  name: string;
  /** The table of a trigger. */
  parent: string | null;
  change: ChangeKind;
  /** The definition on the source side, and on the target side. */
  source: string | null;
  target: string | null;
  statements: string[];
  warnings: string[];
}

/** The differences between two schemas, and what the comparison could not tell. */
export interface SchemaChanges {
  changes: ObjectChange[];
  warnings: string[];
}

/** A table of a schema with its details (ER diagram, linter). */
export interface SchemaTable {
  name: string;
  comment: string | null;
  details: TableDetails;
  /** Why the details could not be read; they are empty then. */
  error: string | null;
}

export type LintKind =
  | "no_primary_key"
  | "unindexed_foreign_key"
  | "duplicate_index"
  | "redundant_index"
  | "foreign_key_type_mismatch"
  | "unreadable";

export type MigrationTool = "flyway" | "liquibase" | "prisma" | "alembic" | "rails";
export type MigrationState = "applied" | "pending" | "divergent" | "failed" | "missing";

/** A migration as the project folder and the database's history table say it is. */
export interface MigrationEntry {
  tool: MigrationTool;
  /** The version, revision, name or changeset id; "R" for a Flyway repeatable migration. */
  id: string;
  description: string;
  /** Relative to the chosen folder; null when the database has it and the folder does not. */
  file: string | null;
  status: MigrationState;
  applied_at: string | null;
  detail: string | null;
}

export interface MigrationToolStatus {
  tool: MigrationTool;
  /** The history table's name in the database; null when it does not exist. */
  history_table: string | null;
  migrations: MigrationEntry[];
}

/** What the schema linter found; `fix` is the statement that fixes it, to review first. */
export interface LintFinding {
  kind: LintKind;
  table: string;
  /** The index or foreign key concerned; `null` for the table itself. */
  object: string | null;
  /** In English; `template` with `values` is the same text, to translate. */
  message: string;
  template: string;
  values: Record<string, string>;
  fix: string | null;
}

/** A foreign key of the catalog: `schema.table (columns)` references `ref_*`. */
export interface CatalogForeignKey {
  schema: string;
  table: string;
  columns: string[];
  ref_schema: string;
  ref_table: string;
  ref_columns: string[];
}

/** Tables and columns by schema, and the foreign keys between them, for autocompletion. */
export interface CompletionCatalog {
  default_schema: string | null;
  schemas: Record<string, Record<string, string[]>>;
  foreign_keys: CatalogForeignKey[];
}

export interface FormatSettings {
  keyword_case: "upper" | "lower" | "preserve";
  /** Spaces per level. */
  indent: number;
}

export interface TransactionState {
  autocommit: boolean;
  open: boolean;
}

/** A value the data editor writes: typed text, NULL or the column default. */
export type CellInput = { kind: "value"; text: string } | { kind: "null" } | { kind: "default" };

export interface ColumnValue {
  /** Result column index. */
  column: number;
  value: CellInput;
}

/** How the database fills a column by itself: numbered when left out (serials,
 *  `AUTO_INCREMENT`, SQLite's rowid), numbered and taking no value (`GENERATED ALWAYS AS
 *  IDENTITY`, SQL Server's `IDENTITY`), or computed (generated columns, `rowversion`). */
export type Generated = "numbered" | "identity" | "computed";

export interface GeneratedColumn {
  name: string;
  kind: Generated;
}

/** Pending changes to a result of one table; see `commands/data.rs`. */
export interface TableChanges {
  table: { schema: string; name: string };
  /** Result columns that identify a row. */
  key: number[];
  /** The key is the table's primary or unique key, not a virtual key: deleted rows are
   *  removed in batches. */
  unique_key: boolean;
  /** Result columns that are the table's own, not expressions. */
  table_columns: number[];
  /** Default expressions by result column. */
  defaults: (string | null)[];
  /** How the database fills each result column by itself, if it does. */
  generated: (Generated | null)[];
  updates: { row: number; values: ColumnValue[] }[];
  inserts: ColumnValue[][];
  deletes: number[];
}

/** An item of a query's select list; see `commands/sql.rs`. */
export type SourceItem = { kind: "all" } | { kind: "column"; name: string } | { kind: "other" };

/** The one table a query reads; `schema` is `null` when left to the session. `items` is `null`
 *  when the result's columns are the table's, matched by name (a MongoDB projection). */
interface QuerySource {
  schema: string | null;
  name: string;
  items: SourceItem[] | null;
}

/** A table a foreign key points to: its key column and the column describing a row. */
export interface Lookup {
  schema: string;
  table: string;
  key: string;
  label: string;
}

/** A foreign key of another table that points at a table. */
export interface ReferencingKey {
  schema: string;
  table: string;
  name: string;
  columns: string[];
  /** The referenced table's columns they hold. */
  ref_columns: string[];
}

/** Totals of a selection; the number ones cover the number columns only. */
export interface SelectionStats {
  cells: number;
  values: number;
  numbers: number;
  sum: number | null;
  avg: number | null;
  min: number | null;
  max: number | null;
  /** `sum`, `min` and `max` as exact decimal text, when every number is an integer or a
   *  decimal of one scale (the numbers above round integers beyond 2^53). */
  sum_exact: string | null;
  min_exact: string | null;
  max_exact: string | null;
}

/** Statistics of one column over selected rows, for the calc panel. */
export interface ColumnStats {
  column: number;
  values: number;
  nulls: number;
  distinct: number;
  /** For number columns. */
  numbers: {
    sum: number;
    avg: number;
    min: number;
    max: number;
    median: number;
    stddev: number | null;
    /** As in `SelectionStats`. */
    sum_exact: string | null;
    min_exact: string | null;
    max_exact: string | null;
  } | null;
  /** Smallest and largest text of other columns. */
  first: string | null;
  last: string | null;
}

/** A geometry in plane coordinates, as `platypus_core::geometry::Shape`. */
export type Shape =
  | { type: "point"; x: number; y: number }
  | { type: "line"; points: [number, number][] }
  /** The outer ring first, then the holes. */
  | { type: "polygon"; rings: [number, number][][] }
  | { type: "circle"; x: number; y: number; r: number }
  | { type: "collection"; items: Shape[] };

/** The geometries of loaded cells, for the map panel. */
export interface Geometries {
  shapes: { row: number; column: number; shape: Shape }[];
  /** Cells that are not NULL and hold no geometry. */
  unreadable: number;
  truncated: boolean;
}

export interface GroupCounts {
  groups: { values: (string | null)[]; count: number }[];
  rows: number;
  distinct: number;
}

/** Clipboard formats of `copyRows`. */
export type CopyFormat = "tsv" | "csv" | "json" | "markdown" | "html" | "insert" | "in_list";

interface SearchResult {
  /** `[row, column]` of the matching cells, row by row. */
  matches: [number, number][];
  /** More cells matched than were reported. */
  truncated: boolean;
}

export type ExportFormat = "csv" | "json" | "ndjson" | "parquet" | "xlsx" | "sql" | "markdown" | "html" | "xml";

export interface ExportOptions {
  format: ExportFormat;
  delimiter: string;
  header: boolean;
  /** CSV: cells a spreadsheet would run as formulas (`=`, `+`, `-`, `@`…) get a leading `'`;
   *  numbers stay. On when left out. */
  formulas_as_text?: boolean;
  /** SQL: the table the INSERT statements write to. */
  table?: string;
  /** SQL: the database the statements are written for. */
  driver?: DriverKind;
  compression?: Compression;
  /** A signed URL (S3, GCS) the finished file is also sent to. */
  upload_url?: string | null;
  /** A bucket the finished file is also sent to, signed with its keys. */
  bucket?: Bucket | null;
  /** Columns written as dots (a NULL stays NULL): sensitive data. */
  masked?: string[];
  /** Columns left out of the file. */
  omitted?: string[];
}

/** A bucket of S3 or a service with its API (GCS with HMAC keys, R2, MinIO), as `s3::Bucket`. */
export interface Bucket {
  /** e.g. `https://s3.eu-west-1.amazonaws.com`. */
  endpoint: string;
  /** `auto` for GCS and R2. */
  region: string;
  bucket: string;
  /** The folder of the files in the bucket. */
  prefix: string;
  access_key: string;
  secret_key: string;
}

export type Compression = "none" | "gzip" | "zstd";

export type ExportEvent =
  | { type: "progress"; rows: number; /** Bytes of a file read, and its size. */ bytes?: [number, number] }
  | { type: "done"; rows: number; elapsed_ms: number; warnings?: string[] }
  /** `rows`: those done before, exactly, for a job that counts them (progress may lag). */
  | { type: "failed"; error: CommandError; rows?: number }
  | { type: "cancelled"; rows?: number };

/** Extensions of the files that open as a database and import into a table. */
export const DATA_FILE_EXTENSIONS = ["csv", "tsv", "json", "ndjson", "jsonl", "parquet", "xlsx", "xlsm", "xls", "ods"];

/** Whether `path` names a data file, which opens as an in-memory DuckDB database on it. */
export const isDataFile = (path: string) => DATA_FILE_EXTENSIONS.includes(path.split(".").pop()?.toLowerCase() ?? "");

/** Whether `c` opens a data file: its database lives in memory, so a copy there would be lost. */
export const opensDataFile = (c: SavedConnection) => c.driver === "duckdb" && isDataFile(c.database);

export interface ImportPreview {
  /** The tables of the file: one, or a workbook's sheets. */
  tables: string[];
  table: string;
  /** For a source table, also what a new table keeps of each column: NOT NULL, the primary
   *  key and a default the target reads. */
  columns: { name: string; source_type: string; target_type: string; not_null?: boolean; primary_key?: boolean; default?: string | null }[];
  rows: (string | null)[][];
}

/** How a CSV or TSV file is read: its encoding (`null` tells it from the bytes) and whether
 *  lines with another number of values are left out instead of failing. */
export interface FileOptions {
  encoding: string | null;
  skip_bad_lines: boolean;
}

/** What happens to the rows already in the table: kept, deleted first, or updated by key. */
export type ImportMode = "append" | "replace" | "upsert";

export interface ImportPlan {
  source_table: string;
  /** The schema of `source_table` when it is another database's. */
  source_schema?: string | null;
  schema: string | null;
  table: string;
  /** Create the table first, from the columns' `data_type`. */
  create: boolean;
  mode?: ImportMode;
  /** The target columns that identify a row, for an upsert. */
  keys?: string[];
  columns: { source: string; target: string; data_type: string | null; not_null?: boolean; default?: string | null }[];
  /** The primary key of a created table. */
  primary_key?: string[];
}

/** What a saved transfer profile does, with the choices of the dialog it was saved from; see
 *  `profiles::ProfileTask`. */
export type ProfileTask =
  | { kind: "export_query"; connection_id: string; database: string | null; sql: string; path: string; options: ExportOptions }
  | {
      kind: "export_tables";
      connection_id: string;
      database: string | null;
      tables: { schema: string | null; name: string }[];
      dir: string;
      options: ExportOptions;
    }
  | { kind: "import_file"; connection_id: string; database: string | null; path: string; plan: ImportPlan; options: FileOptions }
  | {
      kind: "transfer_table";
      source_connection_id: string;
      source_database: string | null;
      target_connection_id: string;
      target_database: string | null;
      plan: ImportPlan;
    }
  | {
      kind: "migrate";
      source_connection_id: string;
      source_database: string | null;
      target_connection_id: string;
      target_database: string | null;
      source_schema: string;
      target_schema: string;
      /** The tables to copy; `null` is the whole schema, read when the profile runs. */
      tables: string[] | null;
      objects: boolean;
    };

/** A named transfer that runs again by hand or from a scheduled task. */
export interface TransferProfile {
  id: string;
  name: string;
  task: ProfileTask;
}

/** What a saved comparison compares; see `compare_profiles::CompareKind`. */
export type CompareKind = "schema" | "table_data" | "schema_data";

/** One side of a saved comparison; the table is set for a comparison of two tables. */
export interface CompareSide {
  connection_id: string;
  database: string | null;
  schema: string;
  table?: string | null;
}

/** The choices of a data comparison, as the dialog keeps them (`TableChoices`). */
export interface CompareDataChoices {
  filter: string;
  target_filter: string;
  delete_missing: boolean;
  key: string[];
  mapping: Record<string, string>;
  exclude: string[];
}

/** A saved comparison that runs again with one click or from a scheduled task. No secrets. */
export interface CompareProfile {
  id: string;
  name: string;
  kind: CompareKind;
  source: CompareSide;
  target: CompareSide;
  /** What a schema comparison does with its script. */
  output?: "editor" | "flyway" | "liquibase" | null;
  /** The ids of the differences (schemas) or the tables (schema data sync) left unticked. */
  excluded: string[];
  /** Whether a schema comparison turns a column that looks renamed into a rename (off when missing). */
  detect_renames?: boolean;
  data?: CompareDataChoices | null;
}

/** A set of connections worked on together; a connection can be in several. */
export interface Project {
  id: string;
  name: string;
  /** `#rrggbb`. */
  color: string;
  /** One or two characters on the project's square. */
  initials: string;
  connections: string[];
  /** Folders of the project's connections; absent when there are none. */
  folders?: ConnectionFolder[];
  /** The folder of each connection not at the root, by connection id. */
  placement?: Record<string, string>;
  /** The folder the project is shared through, when it is a shared project (the app reads
   *  and writes `platypus-project.toml` and `scripts/` there). */
  shared?: { path: string; share_user: boolean };
}

/** A folder of connections inside a project. */
export interface ConnectionFolder {
  id: string;
  name: string;
  /** Absent at the project's root. */
  parent?: string | null;
}

/** What a note or tag is on: `database` empty for the connection's own, `column` for the object. */
export interface CatalogKey {
  database: string;
  schema: string;
  object: string;
  column: string;
}

/** A local note and tags, never written to the database. */
export interface CatalogEntry {
  key: CatalogKey;
  note: string;
  tags: string[];
}

interface TagCount {
  tag: string;
  count: number;
}

/** The column picked to describe a table's rows beside the foreign keys to it; `key.column` is empty. */
export interface DisplayColumn {
  key: CatalogKey;
  column: string;
}

/** Where a column of a table is used: an object of its schema (`kind` set), or a saved script
 *  (`name` its path in `ColumnUsage.scripts_root`). */
export interface ColumnUse {
  column: string;
  kind: ObjectKind | null;
  name: string;
  parent: string | null;
  /** The first line naming the column, from 1, and its text. */
  line: number;
  excerpt: string;
}

export interface ColumnUsage {
  /** `null` when the scripts' folder cannot be read: no script is searched. */
  scripts_root: string | null;
  uses: ColumnUse[];
}

/** A column the user marked sensitive or not, over the rules on names and types. */
export interface SensitiveColumn {
  key: CatalogKey;
  sensitive: boolean;
}

export type DocsFormat = "markdown" | "html";

/** What the schema documentation covers and where it is written. */
export interface DocsRequest {
  title: string;
  schemas: string[];
  views: boolean;
  diagrams: boolean;
  notes: boolean;
  format: DocsFormat;
  path: string;
}

type DocsEvent =
  | { kind: "progress"; done: number; total: number }
  | { kind: "finished"; path: string }
  | { kind: "failed"; message: string };

/** A folder of projects in the rail; a project is in one at most. */
export interface ProjectFolder {
  id: string;
  name: string;
  /** `#rrggbb`. */
  color: string;
  projects: string[];
  collapsed: boolean;
}

/** One project read from another tool's file; `name` is null for files of one set of
 *  connections. */
export interface ImportedProject {
  name: string | null;
  /** Each folder as its names from the root, parents first. */
  folders: string[][];
  connections: SavedConnection[];
  /** The folder of each connection not at the root, by connection id. */
  placement: Record<string, string[]>;
  /** The connections of the file that are not imported. */
  skipped: SkippedConnection[];
  /** What a connection needs before it can connect, by connection id. */
  notes: Record<string, ImportNote[]>;
  /** What to know about the project as a whole. */
  project_notes: ProjectNote[];
  /** The connections that come with a saved password; the passwords stay in the backend. */
  with_password: string[];
}

/** A connection of the file to a database the import does not read, with the tool's own
 *  ids of the database and its driver. */
export interface SkippedConnection {
  name: string;
  provider: string;
  driver: string;
}

/** Windows or Entra ID logins, which the SQL Server driver does not do, a named instance
 *  without a port, and a database file that is not there. */
export type ImportNote =
  | { kind: "windows_auth" }
  | { kind: "entra_auth" }
  | { kind: "named_instance"; instance: string }
  | { kind: "missing_file"; path: string }
  | { kind: "cataloged_alias"; alias: string };

/** About a pasted URL or connection string: the notes of an import, and the parameters it
 *  left out (by name). */
export type ParseNote = ImportNote | { kind: "ignored"; keys: string[] } | { kind: "other_hosts"; hosts: string[] };

/** The connection form's fields read from a pasted URL or connection string. */
export interface ParsedConnection {
  driver: DriverKind;
  host: string;
  port: number | null;
  database: string;
  user: string;
  password: string | null;
  ssl_mode: SslMode;
  ssl_root_cert: string | null;
  ssl_client_cert: string | null;
  ssl_client_key: string | null;
  options: Record<string, string>;
  notes: ParseNote[];
}

/** DBeaver keeps no saved logins for the project, or they could not be read. */
export type ProjectNote = { kind: "no_saved_logins" } | { kind: "saved_logins_unreadable" };

export type ImportInto =
  | { kind: "new_project"; name: string }
  | { kind: "existing"; id: string }
  | { kind: "none" };

export interface ImportRequest {
  targets: { project: ImportedProject; into: ImportInto }[];
  /** A rail folder with this name holds the new projects. */
  rail_folder: string | null;
  /** Saves the passwords read with the file; otherwise each connection asks on first use. */
  passwords: boolean;
  /** Imported connections that replace a saved one, imported id → saved id. */
  replace: Record<string, string>;
}

/** Connections, projects and rail folders, after a change that touches more than one. */
export interface Workspace {
  connections: SavedConnection[];
  projects: Project[];
  project_folders: ProjectFolder[];
}

/** The sample database, opened: its connection and the first of its scripts. */
interface SampleDatabase {
  workspace: Workspace;
  connection: string;
  script: string;
}

interface AppInfo {
  name: string;
  version: string;
  /** The commit and date the app is built from, e.g. "82678c0 · 2026-10-27 16:52". */
  build: string | null;
  /** Developer tools are open, as for the end-to-end tests: the page gets test hooks. */
  devtools: boolean;
  /** A portable copy: its data is in the `data` folder next to it, and it updates by
   *  replacing its executable. */
  portable: boolean;
  /** The package manager that installed the app (Flatpak, AUR) and updates it. */
  package_manager: string | null;
  os: string;
  arch: string;
}

/** Normalizes anything thrown by `invoke` into a `CommandError`. */
/** Puts the backend's own messages in the interface's language (`storeErrors.ts`, set at
 *  start: importing it here would import this module back through the settings). */
let appMessage = (message: string) => message;
export function translateAppMessages(translate: (message: string) => string) {
  appMessage = translate;
}

/** The error a command failed with; the app's own messages in the interface's language, the
 *  databases' as they are. */
export function toCommandError(e: unknown): CommandError {
  if (e && typeof e === "object" && "kind" in e && "message" in e) {
    const error = e as CommandError;
    return error.kind === "database" ? error : { ...error, message: appMessage(error.message) };
  }
  return { kind: "other", message: String(e), code: null, detail: null, hint: null, position: null };
}

// Analysis (group M): column statistics

/** A result column at a glance, over the rows loaded (`column_profile`). */
export interface ColumnProfile {
  rows: number;
  nulls: number;
  distinct: number;
  /** As shown; by value for numbers and dates, by text otherwise; `null` for binary, JSON
   *  and composite columns. */
  min: string | null;
  max: string | null;
  /** Numbers and dates: 20 equal ranges. */
  histogram: { from: string; to: string; count: number }[];
  /** Text: the 5 most frequent values. */
  top: { value: string; count: number }[];
  /** Over every row of the result, not only the loaded ones. */
  complete: boolean;
}

/** What a text value looks like (see `crates/platypus-local/src/patterns.rs`): the first eight
 *  are formats, the last two properties on top of them. */
export type ValuePattern =
  | "email"
  | "url"
  | "uuid"
  | "iso_date"
  | "date_like"
  | "integer"
  | "decimal"
  | "phone"
  | "spaces"
  | "mixed_case";

/** One column of a table profile: the hover statistics plus what a full read tells. */
export interface TableColumnProfile {
  name: string;
  data_type: string;
  /** The type the database reported, when the driver told it. */
  db_type: string | null;
  kind: "number" | "time" | "text" | "other";
  rows: number;
  nulls: number;
  distinct: number;
  min: string | null;
  max: string | null;
  histogram: { from: string; to: string; count: number }[];
  top: { value: string; count: number }[];
  /** Text: values that are the empty string. */
  empty: number;
  numbers: { mean: number; stddev: number | null; q1: number; median: number; q3: number } | null;
  /** Text: length in characters. */
  lengths: { min: number; avg: number; max: number } | null;
  patterns: {
    /** Values looked at: not NULL and not empty. */
    checked: number;
    /** The format at least half of the values have. */
    dominant: ValuePattern | null;
    shares: { pattern: ValuePattern; count: number; share: number }[];
    /** Values that break the format a column mostly has. */
    exceptions: string[];
  } | null;
  /** Numbers past the IQR fences; `null` when there are none. */
  outliers: { count: number; share: number; low_fence: number; high_fence: number; examples: string[] } | null;
}

export interface TableProfile {
  /** Rows read. */
  rows: number;
  columns: TableColumnProfile[];
  /** Why not every row was read: the row budget or the memory limit. */
  cut: "rows" | "memory" | null;
}

// Analysis (group M): charts
/** What a chart draws, columns by position (`analysis/chartConfig.ts` makes it). */
export interface ChartRequest {
  kind: "bar" | "line" | "scatter" | "pie";
  x: number;
  y: number[];
  aggregate: "sum" | "count" | "avg" | "min" | "max";
}

/** A chart's data over the loaded rows. */
export interface ChartData {
  /** Bars and pie use `categories` and `values`; lines and scatter `points`, X as a number,
   *  milliseconds since the epoch or a category's position. */
  x_axis: "category" | "number" | "time";
  /** `null` is the category of SQL NULL, apart from the text "NULL". */
  categories: (string | null)[];
  /** The last category gathers the ones left out. */
  other: boolean;
  /** A value is `null` where a category has no number to aggregate (no bar, not 0). */
  series: { name: string; values: (number | null)[]; points: [number, number][] }[];
  rows: number;
  /** Points were reduced or categories gathered to keep the chart light. */
  reduced: boolean;
}

// Analysis (group M): SQL on results
/** A table of the in-memory database of "Query with SQL" and the result it copies. */
export interface ResultTable {
  job_id: number;
  table: string;
}

/** Why a table of "Query with SQL" lacks rows of its result: reading stopped at the memory
 *  limit, or for another reason (an error, a cancel, a script's row limit). */
export type ResultPartial = "memory_limit" | "stopped";

/** The temporary DuckDB connection of "Query with SQL"; `partial` when a table lacks rows. */
interface OpenedResultDb {
  connection: SavedConnection;
  partial: ResultPartial | null;
  /** The time zones the results' timestamps name, when more than one: SQL shows their
   *  instants in the first. */
  zones: string[];
}

/** A table to copy into the DuckDB of "Query across databases". */
export interface AcrossSource {
  session_id: number;
  schema: string | null;
  table: string;
  /** The condition of a `WHERE`, without the keyword. */
  filter: string | null;
  /** The table's name in the DuckDB. */
  name: string;
  /** How an error names this source. */
  label: string;
}

/** A table of the DuckDB, as loaded; `cut` when the memory limit stopped the reading. */
interface AcrossTable {
  name: string;
  columns: string[];
  rows: number;
  cut: boolean;
}

interface OpenedAcross {
  connection: SavedConnection;
  tables: AcrossTable[];
  /** As `OpenedResultDb.zones`. */
  zones: string[];
}

// Analysis (group M): saved results
/** A column of a saved result: the type the database named, else Arrow's. */
export interface SavedResultColumn {
  name: string;
  data_type: string;
}

/** A result kept as a file, to open without its connection. */
export interface SavedResult {
  id: string;
  name: string;
  sql: string;
  /** The connection's name and driver when it was saved. */
  connection: string;
  driver: string;
  database: string | null;
  /** UTC, ISO 8601. */
  saved_at: string;
  rows: number;
  columns: SavedResultColumn[];
  /** The result had more rows than were saved. */
  partial: boolean;
}

/** What the page tells about a result it saves. */
interface SavedResultOrigin {
  name: string;
  sql: string;
  connection: string;
  driver: string;
  database: string | null;
}

/** A saved result read into the temporary DuckDB connection that holds it as `result`. */
interface OpenedSavedResult {
  connection: SavedConnection;
  result: SavedResult;
}

// Analysis (group M): compare with the previous run
/** A row of a diff: as it is now (a removed row as it was); a changed row has the columns that
 *  differ with their previous value. */
export interface DiffRow {
  change: "added" | "removed" | "changed";
  values: (string | null)[];
  before: [number, string | null][];
}

/** What changed since the previous run of a statement. */
export interface Diff {
  columns: string[];
  added: number;
  removed: number;
  changed: number;
  /** Rows matched by the table's key; otherwise by all their values. */
  keyed: boolean;
  /** At most 10,000; the counts go on. */
  rows: DiffRow[];
  truncated: boolean;
  /** The rows each run had loaded. */
  before_rows: number;
  after_rows: number;
  /** Both runs were loaded in full. Otherwise added rows are counted only when the previous
   *  run was complete, removed rows only when the new one is. */
  complete: boolean;
}

export const api = {
  appInfo: () => invoke<AppInfo>("app_info"),
  /** Opens an `http`, `https` or `mailto` address in the system browser or mail client. */
  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),
  diagnosticsInfo: () => invoke<DiagnosticsInfo>("diagnostics_info"),
  dismissCrash: () => invoke<void>("dismiss_crash"),
  logError: (message: string) => invoke<void>("log_error", { message }),
  saveDiagnostics: (path: string) => invoke<void>("save_diagnostics", { path }),
  agentSetup: () => invoke<AgentSetup>("agent_setup"),
  agentBlockers: () => invoke<Record<string, AgentBlocker>>("agent_blockers"),
  agentBridge: () => invoke<BridgeStatus>("agent_bridge"),
  /** Starts the bridge again after its settings changed. */
  restartAgentBridge: () => invoke<BridgeStatus>("restart_agent_bridge"),
  regenerateAgentToken: () => invoke<BridgeStatus>("regenerate_agent_token"),
  /** Answers a change an agent asked for; `false` when it no longer waits. */
  answerAgentWrite: (id: string, verdict: Verdict) => invoke<boolean>("answer_agent_write", { id, verdict }),
  /** The changes waiting for an answer, the oldest first, with how long each has waited. */
  agentWritesWaiting: () => invoke<{ request: WriteRequest; waited_ms: number }[]>("agent_writes_waiting"),
  /** Answers an agent's request to see the user's work; `false` when it no longer waits. */
  answerAgentContext: (id: string, verdict: ContextVerdict) => invoke<boolean>("agent_answer_context", { id, verdict }),
  answerAgentDiagram: (id: string, answer: DiagramAnswer) => invoke<boolean>("agent_answer_diagram", { id, answer }),
  /** The requests to see the user's work waiting for an answer, the oldest first. */
  agentContextsWaiting: () => invoke<{ request: ContextRequest; waited_ms: number }[]>("agent_contexts_waiting"),
  connectedAgents: () => invoke<ConnectedAgent[]>("connected_agents"),
  staleAgentRegistrations: () => invoke<StaleRegistration[]>("stale_agent_registrations"),
  agentClients: () => invoke<AgentClient[]>("agent_clients"),
  installAgentClient: (id: string) => invoke<InstalledClient>("install_agent_client", { id }),
  agentCalls: (query: AgentCallQuery) => invoke<AgentCall[]>("agent_calls", { query }),
  agentSessions: (limit: number) => invoke<AgentSession[]>("agent_sessions", { limit }),
  agentReport: (query: AgentCallQuery) => invoke<AgentReportAgent[]>("agent_report", { query }),
  agentCallsExport: (query: AgentCallQuery) => invoke<string>("agent_calls_export", { query }),
  clearAgentCalls: () => invoke<void>("clear_agent_calls"),
  takeAgentProposals: () => invoke<AgentProposal[]>("take_agent_proposals"),
  /** Checks the rows an agent proposed against the session's table; rejects with why not. */
  proposedViewer: (sessionId: number, edits: string) => invoke<ProposedViewer>("proposed_viewer", { sessionId, edits }),
  listConnections: () => invoke<SavedConnection[]>("list_connections"),
  /** Opens a window for a tab (as `persistTab` saves it); the window's label. */
  openTabWindow: (tab: string, title: string) => invoke<string>("open_tab_window", { tab, title }),
  /** The tab that waits for the window `label`, once. */
  takeWindowTab: (label: string) => invoke<string | null>("take_window_tab", { label }),
  openQuickWindow: (title: string) => invoke<void>("open_quick_window", { title }),
  /** Shows the tray icon with its menu (quick query, show, quit, then the quick window's
   *  title); `null` removes it. */
  setTray: (labels: [string, string, string, string] | null) => invoke<void>("set_tray", { labels }),
  /** Builds the sample SQLite database if needed, with its connection (in `project` too)
   *  and its scripts. */
  openSampleDatabase: (project: string | null) => invoke<SampleDatabase>("open_sample_database", { project }),
  defaultConnection: (driver: DriverKind) =>
    invoke<SavedConnection>("default_connection", { driver }),
  /** Reads a URL (`postgres://…`), a JDBC URL or a `Server=…;Database=…` string; `driver`
   *  is the form's, which a string that names none is read for. */
  parseConnectionUrl: (input: string, driver: DriverKind | null = null) =>
    invoke<ParsedConnection>("parse_connection_url", { input, driver }),
  /** The URL of a saved connection, without its password. */
  connectionUrl: (connectionId: string) => invoke<string>("connection_url", { connectionId }),
  /** The URL of a form's settings, without a password; `null` when the driver has none. */
  formConnectionUrl: (connection: SavedConnection) => invoke<string | null>("form_connection_url", { connection }),
  /** Whether this build can sign in to PostgreSQL with Kerberos. */
  kerberosAvailable: () => invoke<boolean>("kerberos_available"),
  /** Whether a password is saved for the connection (a locked one counts). */
  connectionHasPassword: (connectionId: string) => invoke<boolean>("connection_has_password", { connectionId }),
  /** Saves the password typed at the prompt of a connection that keeps it in the keychain. */
  rememberPassword: (connectionId: string, password: string) =>
    invoke<void>("remember_password", { connectionId, password }),
  /** Saves a copy of a connection, with its secrets, next to it. */
  duplicateConnection: (id: string) =>
    invoke<{ connection: SavedConnection; workspace: Workspace }>("duplicate_connection", { id }),
  /** `projects` replaces the projects the connection is in; `null` leaves them. */
  saveConnection: (
    connection: SavedConnection,
    password: PasswordInput,
    sshSecrets: SshSecrets = {},
    projects: string[] | null = null,
  ) => invoke<SavedConnection[]>("save_connection", { connection, password, sshSecrets, projects }),
  detectImports: () => invoke<ImportFile[]>("detect_imports"),
  /** The projects and connections in another tool's file; nothing is saved yet. */
  readImport: (source: ImportSource, path: string, password?: string) =>
    invoke<ImportedProject[]>("read_import", { source, path, password: password ?? null }),
  /** Writes the picked connections to a `.platypusconn` file. */
  exportConnections: (request: ExportRequest, path: string) => invoke<void>("export_connections", { request, path }),
  /** Saves what was picked from an import, all or nothing. */
  saveImported: (request: ImportRequest) => invoke<Workspace>("save_imported", { request }),
  /** Drops the passwords `readImport` keeps for `saveImported`. */
  forgetImport: () => invoke<void>("forget_import"),
  listProjects: () => invoke<Project[]>("list_projects"),
  // Group O: encrypted folder sync and shared team projects
  syncStatus: () => invoke<SyncStatus>("sync_status"),
  /** Chooses the sync folder and passphrase (`null`: keep the saved one) and when it runs. */
  syncConfigure: (folder: string, passphrase: string | null, intervalMinutes: number, onStart: boolean) =>
    invoke<SyncStatus>("sync_configure", { folder, passphrase, intervalMinutes, onStart }),
  syncDisconnect: () => invoke<SyncStatus>("sync_disconnect"),
  syncClearConflicts: () => invoke<SyncStatus>("sync_clear_conflicts"),
  syncNow: () => invoke<SyncReport>("sync_now"),
  shareProject: (projectId: string, folder: string, shareUser: boolean) =>
    invoke<Workspace>("share_project", { projectId, folder, shareUser }),
  openSharedProject: (folder: string) => invoke<OpenedShared>("open_shared_project", { folder }),
  refreshSharedProjects: () => invoke<SharedNotice[]>("refresh_shared_projects"),
  agentPolicyChanges: (marks: boolean) => invoke<AgentPolicyChange[]>("agent_policy_changes", { marks }),
  answerAgentPolicy: (accept: boolean, changes: AgentPolicyChange[]) => invoke<void>("answer_agent_policy", { accept, changes }),
  saveProject: (project: Project) => invoke<Project[]>("save_project", { project }),
  /** Deletes a project; its connections stay. */
  deleteProject: (id: string) => invoke<Project[]>("delete_project", { id }),
  setProjectMembership: (connectionId: string, projectId: string, member: boolean) =>
    invoke<Project[]>("set_project_membership", { connectionId, projectId, member }),
  /** The initials a project gets from its name. */
  projectInitials: (name: string) => invoke<string>("project_initials", { name }),
  createConnectionFolder: (projectId: string, name: string, parent: string | null) =>
    invoke<Project[]>("create_connection_folder", { projectId, name, parent }),
  renameConnectionFolder: (projectId: string, folderId: string, name: string) =>
    invoke<Project[]>("rename_connection_folder", { projectId, folderId, name }),
  moveConnectionFolder: (projectId: string, folderId: string, parent: string | null) =>
    invoke<Project[]>("move_connection_folder", { projectId, folderId, parent }),
  /** Deletes a folder; what it holds moves up to its parent. */
  deleteConnectionFolder: (projectId: string, folderId: string) =>
    invoke<Project[]>("delete_connection_folder", { projectId, folderId }),
  /** Puts a connection into a folder of the project, or at its root with `null`. */
  placeConnection: (projectId: string, connectionId: string, folderId: string | null) =>
    invoke<Project[]>("place_connection", { projectId, connectionId, folderId }),
  /** Moves a connection into a folder of the project (`null`: its root), just before
   *  `before` or after the last connection there. */
  arrangeConnection: (projectId: string, connectionId: string, folderId: string | null, before: string | null) =>
    invoke<Project[]>("arrange_connection", { projectId, connectionId, folderId, before }),
  /** Moves a folder into `parent` (`null`: the root), just before the folder `before` or
   *  after the last one there. */
  arrangeConnectionFolder: (projectId: string, folderId: string, parent: string | null, before: string | null) =>
    invoke<Project[]>("arrange_connection_folder", { projectId, folderId, parent, before }),
  /** Drops the connection `dragged` onto `target`: a new folder named `name` holds both. */
  groupConnections: (projectId: string, target: string, dragged: string, name: string) =>
    invoke<{ folder: string; projects: Project[] }>("group_connections", { projectId, target, dragged, name }),
  /** Moves a connection in the list All connections shows: before `before`, or to the end. */
  reorderConnection: (connectionId: string, before: string | null) =>
    invoke<Workspace>("reorder_connection", { connectionId, before }),
  listProjectFolders: () => invoke<ProjectFolder[]>("list_project_folders"),
  /** Drops `dragged` onto `target` in the rail: both end up in one folder. */
  groupProjects: (target: string, dragged: string) => invoke<Workspace>("group_projects", { target, dragged }),
  saveProjectFolder: (folder: ProjectFolder) => invoke<Workspace>("save_project_folder", { folder }),
  /** Moves a project into a rail folder at `index`, or out of any with `null`. */
  setProjectFolder: (projectId: string, folderId: string | null, index: number | null = null) =>
    invoke<Workspace>("set_project_folder", { projectId, folderId, index }),
  ungroupProjects: (folderId: string) => invoke<Workspace>("ungroup_projects", { folderId }),
  reorderProjects: (order: string[]) => invoke<Workspace>("reorder_projects", { order }),
  deleteConnection: (id: string) => invoke<SavedConnection[]>("delete_connection", { id }),
  /** Sets a table's virtual key; no columns remove it. */
  setVirtualKey: (connectionId: string, schema: string, table: string, columns: string[]) =>
    invoke<SavedConnection[]>("set_virtual_key", { connectionId, schema, table, columns }),
  testConnection: (connection: SavedConnection, password: PasswordInput, sshSecrets: SshSecrets = {}) =>
    invoke<ServerInfo>("test_connection", { connection, password, sshSecrets }),
  /** `database` opens another database of the same server instead of the saved one. A `side`
   *  session (the navigator's) stays in autocommit mode on production too. */
  openSession: (connectionId: string, password?: string, database?: string | null, side = false, init?: "run" | "skip") =>
    /** `minimum`: the oldest version tested, when the server is older. */
    invoke<{ session_id: number; server: ServerInfo; capabilities: Capabilities; minimum: string | null }>("open_session", {
      connectionId,
      password: password ?? null,
      database: database ?? null,
      side,
      init: init ?? null,
    }),
  closeSession: (sessionId: number) => invoke<void>("close_session", { sessionId }),
  /** Checks an idle session, reopening it if the server dropped it. */
  pingSession: (sessionId: number) =>
    invoke<{ state: "ok"; latency_ms: number; reconnected: boolean } | { state: "busy" }>("ping_session", {
      sessionId,
    }),
  vaultStatus: () => invoke<VaultStatus>("vault_status"),
  unlockVault: (password: string) => invoke<VaultStatus>("unlock_vault", { password }),
  lockVault: () => invoke<VaultStatus>("lock_vault"),
  /** Moves the saved passwords from the keychain into a file encrypted with `password`. */
  enableVault: (password: string) => invoke<VaultStatus>("enable_vault", { password }),
  /** Moves them back to the keychain; `password` is the current master password. */
  disableVault: (password: string) => invoke<VaultStatus>("disable_vault", { password }),
  changeVaultPassword: (current: string, password: string) =>
    invoke<VaultStatus>("change_vault_password", { current, password }),
  listNetworkProfiles: () => invoke<NetworkProfile[]>("list_network_profiles"),
  saveNetworkProfile: (profile: NetworkProfile, sshSecrets: SshSecrets = {}) =>
    invoke<NetworkProfile[]>("save_network_profile", { profile, sshSecrets }),
  /** Refused while a connection uses the profile. */
  deleteNetworkProfile: (id: string) => invoke<NetworkProfile[]>("delete_network_profile", { id }),
  /** `limit` caps fetched rows and frees the session afterwards (script mode); `history`
   *  false keeps the run out of the query history. */
  runQuery: (
    sessionId: number,
    sql: string,
    limit: number | null,
    onEvent: (e: QueryEvent) => void,
    history = true,
  ) => {
    const channel = new Channel<QueryEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("run_query", { sessionId, sql, limit, history, onEvent: channel });
  },
  listSchemas: (sessionId: number) => invoke<SchemaMeta[]>("list_schemas", { sessionId }),
  listObjects: (sessionId: number, schema: string) =>
    invoke<ObjectMeta[]>("list_objects", { sessionId, schema }),
  searchMetadata: (sessionId: number, needle: string) =>
    invoke<MetadataMatch[]>("search_metadata", { sessionId, needle }),
  searchTableData: (sessionId: number, schema: string, table: string, needle: string) =>
    invoke<TableHits>("search_table_data", { sessionId, schema, table, needle }),
  tableDetails: (sessionId: number, schema: string, table: string) =>
    invoke<TableDetails>("table_details", { sessionId, schema, table }),
  /** The columns of a table the database fills by itself; empty when unknown. */
  generatedColumns: (sessionId: number, schema: string, table: string) =>
    invoke<GeneratedColumn[]>("generated_columns", { sessionId, schema, table }),
  referencingKeys: (sessionId: number, schema: string, table: string) =>
    invoke<ReferencingKey[]>("referencing_keys", { sessionId, schema, table }),
  transactionState: (sessionId: number) => invoke<TransactionState>("transaction_state", { sessionId }),
  setAutocommit: (sessionId: number, on: boolean) =>
    invoke<TransactionState>("set_autocommit", { sessionId, on }),
  /** Commits (`commit`) or rolls back; unfinished results of the session stop fetching. */
  endTransaction: (sessionId: number, commit: boolean) =>
    invoke<TransactionState>("end_transaction", { sessionId, commit }),
  completionCatalog: (sessionId: number) => invoke<CompletionCatalog>("completion_catalog", { sessionId }),
  queryValue: (sessionId: number, sql: string) => invoke<string | null>("query_value", { sessionId, sql }),
  /** About how many rows a table has, from the statistics; `null` when unknown. */
  estimateRows: (sessionId: number, schema: string | null, table: string) =>
    invoke<number | null>("estimate_rows", { sessionId, schema, table }),
  /** `[key, label]` pairs of `values`, or with `null` the first `limit` rows by label. */
  lookupValues: (sessionId: number, lookup: Lookup, values: string[] | null, limit: number) =>
    invoke<[string | null, string | null][]>("lookup_values", { sessionId, lookup, values, limit }),
  /** Re-runs `sql` on its own connection, streaming every row to `path`. */
  exportQuery: (
    sessionId: number,
    sql: string,
    path: string,
    options: ExportOptions,
    onEvent: (e: ExportEvent) => void,
  ) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("export_query", { sessionId, sql, path, options, onEvent: channel });
  },
  /** Writes the rows a result has already loaded. */
  exportRows: (jobId: number, path: string, options: ExportOptions) =>
    invoke<number>("export_rows", { jobId, path, options }),
  cancelExport: (exportId: number) => invoke<void>("cancel_export", { exportId }),
  /** Exports each table to `<dir>/<table>.<extension>` on its own connection; cancelled with
   *  `cancelExport`. */
  exportTables: (
    sessionId: number,
    tables: { schema: string | null; name: string }[],
    dir: string,
    options: ExportOptions,
    onEvent: (e: ExportEvent) => void,
  ) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("export_tables", { sessionId, tables, dir, options, onEvent: channel });
  },
  /** Runs the SQL file at `path` (`.gz`, `.zst` too) on a connection of its own, with
   *  `transaction` all in one; progress counts statements. Cancelled with `cancelExport`. */
  runSqlFile: (sessionId: number, path: string, transaction: boolean, onEvent: (e: ExportEvent) => void) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("run_sql_file", { sessionId, path, transaction, onEvent: channel });
  },
  /** Writes `schema`'s DDL, with `data` its rows too, to an SQL file at `path` (gzip or
   *  zstd by its extension); with `tables`, those objects alone. Cancelled with `cancelExport`. */
  dumpSql: (sessionId: number, schema: string, path: string, data: boolean, tables: string[] | null, onEvent: (e: ExportEvent) => void) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("dump_sql", { sessionId, schema, path, data, tables, onEvent: channel });
  },
  /** Reads the rows `sql` (an UPDATE or DELETE) is about to change on the session, and keeps
   *  them as the statements that put them back. */
  takeSnapshot: (sessionId: number, database: string | null, sql: string) =>
    invoke<SnapshotOutcome>("take_snapshot", { sessionId, database, sql }),
  /** The snapshots kept, newest first. */
  listSnapshots: () => invoke<SnapshotMeta[]>("list_snapshots"),
  snapshotRestore: (id: string) => invoke<string[]>("snapshot_restore", { id }),
  deleteSnapshot: (id: string) => invoke<void>("delete_snapshot", { id }),
  /** The tables of a data file and the first rows of `table`, with the column types they
   *  would take in the session's database. */
  previewImport: (sessionId: number, path: string, table: string | null, options: FileOptions | null = null) =>
    invoke<ImportPreview>("preview_import", { sessionId, path, table, options }),
  /** Creates tables of the source session's schema in the target session's and copies their
   *  rows, then their foreign keys; cancelled with `cancelExport`. */
  migrateTables: (
    sourceSessionId: number,
    targetSessionId: number,
    sourceSchema: string,
    targetSchema: string,
    tables: string[],
    /** Also the schema's views, routines and triggers. */
    objects: boolean,
    onEvent: (e: ExportEvent) => void,
  ) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("migrate_tables", {
      sourceSessionId,
      targetSessionId,
      sourceSchema,
      targetSchema,
      tables,
      objects,
      onEvent: channel,
    });
  },
  /** Adds `rows` fake rows to a table, each column filled by its generator; cancelled with
   *  `cancelExport`. */
  fakeRows: (
    sessionId: number,
    schema: string | null,
    table: string,
    rows: number,
    columns: { name: string; generator: object }[],
    onEvent: (e: ExportEvent) => void,
  ) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("fake_rows", { sessionId, schema, table, rows, columns, onEvent: channel });
  },
  /** Saves the clipboard's text to a new `pasted.csv`; returns its path. */
  clipboardToFile: () => invoke<string>("clipboard_to_file"),
  /** Deletes a file of `clipboardToFile`. */
  discardPastedFile: (path: string) => invoke<void>("discard_pasted_file", { path }),
  /** The first rows of a table of the source session, with the column types they would take in
   *  the target session's database. */
  previewTransfer: (sourceSessionId: number, schema: string | null, table: string, targetSessionId: number) =>
    invoke<ImportPreview>("preview_transfer", { sourceSessionId, schema, table, targetSessionId }),
  /** Copies a table between the databases of two sessions; cancelled with `cancelExport`. */
  transferTable: (sourceSessionId: number, targetSessionId: number, plan: ImportPlan, onEvent: (e: ExportEvent) => void) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("transfer_table", { sourceSessionId, targetSessionId, plan, onEvent: channel });
  },
  /** What is installed for `driver` and what the registry offers. */
  driverStatus: (driver: DriverKind) => invoke<DriverStatus>("driver_status", { driver }),
  /** Downloads and installs the driver of `driver`; stopped by `cancelDriverInstall`. */
  installDriver: (driver: DriverKind, onEvent: (e: DriverInstallEvent) => void) => {
    const channel = new Channel<DriverInstallEvent>();
    channel.onmessage = onEvent;
    return invoke<InstalledDriver>("install_driver", { driver, onEvent: channel });
  },
  /** Stops the download of `driver`'s driver. */
  cancelDriverInstall: (driver: DriverKind) => invoke<void>("cancel_driver_install", { driver }),
  listDrivers: () => invoke<InstalledDriver[]>("list_drivers"),
  /** Removes a downloaded driver; returns the ones left. */
  removeDriver: (name: string) => invoke<InstalledDriver[]>("remove_driver", { name }),
  /** The installed and the available versions of the downloaded driver of `driver`. */
  driverVersions: (driver: DriverKind) => invoke<DriverVersions>("driver_versions", { driver }),
  /** Downloads one version of the driver and makes it the active one; the others stay. */
  installDriverVersion: (driver: DriverKind, version: string, onEvent: (e: DriverInstallEvent) => void) => {
    const channel = new Channel<DriverInstallEvent>();
    channel.onmessage = onEvent;
    return invoke<InstalledDriver>("install_driver_version", { driver, version, onEvent: channel });
  },
  /** Makes an installed version the one connections use. */
  activateDriverVersion: (driver: DriverKind, version: string) =>
    invoke<InstalledDriver>("activate_driver_version", { driver, version }),
  /** Deletes one installed version; returns the ones left. Refused for the active version
   *  while a connection of that database is open. */
  removeDriverVersion: (driver: DriverKind, version: string) =>
    invoke<InstalledDriverVersion[]>("remove_driver_version", { driver, version }),
  /** Looks for newer versions of the installed drivers; unless `force`, at most once a day. */
  checkDriverUpdates: (force: boolean) => invoke<DriverUpdateCheck>("check_driver_updates", { force }),
  /** Connects with the password the connection keeps, lists its schemas and runs `SELECT 1`. */
  probeConnection: (connection: SavedConnection) => invoke<ConnectionProbe>("probe_connection", { connection }),
  vendorDriverStatus: (driver: DriverKind) => invoke<VendorStatus>("vendor_driver_status", { driver }),
  /** Downloads the vendor's client of `driver` and registers it where needed (UAC on Windows). */
  installVendorDriver: (driver: DriverKind, onEvent: (e: VendorInstallEvent) => void) => {
    const channel = new Channel<VendorInstallEvent>();
    channel.onmessage = onEvent;
    return invoke<VendorStatus>("install_vendor_driver", { driver, onEvent: channel });
  },
  /** Stops the download of `driver`'s client. */
  cancelVendorInstall: (driver: DriverKind) => invoke<void>("cancel_vendor_install", { driver }),
  /** Unregisters (as administrator) and deletes the vendor's client of `driver`. */
  removeVendorDriver: (driver: DriverKind) => invoke<VendorStatus>("remove_vendor_driver", { driver }),
  odbcSystem: () => invoke<OdbcSystem>("odbc_system"),
  /** Imports a data file into the session's database on its own connection; cancelled with
   *  `cancelExport`. */
  importFile: (sessionId: number, path: string, plan: ImportPlan, options: FileOptions | null, onEvent: (e: ExportEvent) => void) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("import_file", { sessionId, path, plan, options, onEvent: channel });
  },
  analyzeSql: (sql: string, driver: DriverKind, cursor: number) =>
    invoke<SqlAnalysis>("analyze_sql", { sql, driver, cursor }),
  formatSql: (sql: string, driver: DriverKind, settings: FormatSettings) =>
    invoke<string>("format_sql", { sql, driver, settings }),
  /** The table a query reads, when its rows are that table's rows. */
  querySource: (sql: string, driver: DriverKind) => invoke<QuerySource | null>("query_source", { sql, driver }),
  lintSql: (sql: string, driver: DriverKind) => invoke<SqlLint>("lint_sql", { sql, driver }),
  /** `sql` sorted by `column` or, with `null`, back to `original` (the ORDER BY it had before
   *  the viewer's sort, from `sqlOrderClause`) or unsorted: only its top-level ORDER BY changes.
   *  With `position` (from 1), the sort names the column by its place in the select list.
   *  `null` when it is not a read-only query the sort can be placed in with certainty. */
  sqlOrderBy: (
    sql: string,
    driver: DriverKind,
    column: string | null,
    desc: boolean,
    original: string | null = null,
    position: number | null = null,
  ) => invoke<string | null>("sql_order_by", { sql, driver, column, desc, original, position }),
  /** The top-level ORDER BY of `sql` as written; `null` when it has none. */
  sqlOrderClause: (sql: string, driver: DriverKind) => invoke<string | null>("sql_order_clause", { sql, driver }),
  /** Whether a header click may rewrite `sql` (see `sqlOrderBy`). */
  sqlSortable: (sql: string, driver: DriverKind) => invoke<boolean>("sql_sortable", { sql, driver }),
  /** The query counting the rows of `sql`; `null` when it cannot be counted. */
  sqlCountQuery: (sql: string, driver: DriverKind) => invoke<string | null>("sql_count_query", { sql, driver }),
  sqlAddLimit: (sql: string, driver: DriverKind, limit: number) =>
    invoke<string | null>("sql_add_limit", { sql, driver, limit }),
  /** `sql` with `condition` added to its top-level WHERE; `null` when it cannot be placed. */
  sqlAddCondition: (sql: string, driver: DriverKind, condition: string) =>
    invoke<string | null>("sql_add_condition", { sql, driver, condition }),
  /** For each result column of `sql`, what a quick filter on it names in the WHERE (`name` for
   *  `name AS n`), or why there is none; `null` when no condition can be added to `sql`. */
  sqlFilterColumns: (sql: string, driver: DriverKind, columns: string[]) =>
    invoke<FilterTarget[] | null>("sql_filter_columns", { sql, driver, columns }),
  /** Saved scripts of a project, `null` for All connections. */
  listScripts: (project: string | null) => invoke<ScriptList>("list_scripts", { project }),
  /** A new empty script; returns its relative path. */
  createScript: (project: string | null, folder: string, name: string, connection: string | null) =>
    invoke<string>("create_script", { project, folder, name, connection }),
  createScriptFolder: (project: string | null, path: string) => invoke<void>("create_script_folder", { project, path }),
  renameScript: (project: string | null, from: string, to: string) => invoke<void>("rename_script", { project, from, to }),
  deleteScript: (project: string | null, path: string) => invoke<void>("delete_script", { project, path }),
  linkScript: (project: string | null, path: string, connection: string | null) =>
    invoke<void>("link_script", { project, path, connection }),
  // Git for the saved scripts (group O)
  gitStatus: (project: string | null) => invoke<GitStatus>("git_status", { project }),
  gitInit: (project: string | null) => invoke<void>("git_init", { project }),
  gitDiff: (project: string | null, path: string) => invoke<GitFileDiff>("git_diff", { project, path }),
  /** Commits `paths`; returns the short id. Fails with kind `git_identity_missing` when Git
   *  does not know the author and no `identity` is given. */
  gitCommit: (project: string | null, paths: string[], message: string, identity: GitIdentity | null) =>
    invoke<string>("git_commit", { project, paths, message, identity }),
  gitFetch: (project: string | null) => invoke<void>("git_fetch", { project }),
  gitPull: (project: string | null) => invoke<GitPullOutcome>("git_pull", { project }),
  gitPullMerge: (project: string | null, identity: GitIdentity | null) =>
    invoke<GitPullOutcome>("git_pull_merge", { project, identity }),
  gitMergeAbort: (project: string | null) => invoke<void>("git_merge_abort", { project }),
  gitPush: (project: string | null) => invoke<void>("git_push", { project }),
  // Dashboards (group M): files in the data folder, per project
  listDashboards: (project: string | null) => invoke<DashboardEntry[]>("list_dashboards", { project }),
  /** The JSON text of a saved dashboard. */
  readDashboard: (project: string | null, name: string) => invoke<string>("read_dashboard", { project, name }),
  /** Saves `contents` (a JSON object) as the dashboard `name`, replacing it. */
  saveDashboard: (project: string | null, name: string, contents: string) =>
    invoke<void>("save_dashboard", { project, name, contents }),
  renameDashboard: (project: string | null, from: string, to: string) =>
    invoke<void>("rename_dashboard", { project, from, to }),
  deleteDashboard: (project: string | null, name: string) => invoke<void>("delete_dashboard", { project, name }),
  /** Runs a script with `psql`, `mysql`, `sqlcmd` or `sqlite3` from the PATH, as the session;
   *  `cancelCli` with the same `runId` stops it. */
  runCli: (sessionId: number, runId: number, script: string) =>
    invoke<CliOutput>("run_cli", { sessionId, runId, script }),
  cancelCli: (runId: number) => invoke<void>("cancel_cli", { runId }),
  /** Backs the session's database up with `pg_dump` or `mysqldump`; `cancelCli(runId)` stops it. */
  backupDatabase: (sessionId: number, runId: number, request: BackupRequest, onEvent: (e: BackupEvent) => void) => {
    const channel = new Channel<BackupEvent>();
    channel.onmessage = onEvent;
    return invoke<void>("backup_database", { sessionId, runId, request, onEvent: channel });
  },
  /** Restores a backup into the session's database; `cancelCli(runId)` stops it. */
  restoreDatabase: (sessionId: number, runId: number, request: RestoreRequest, onEvent: (e: BackupEvent) => void) => {
    const channel = new Channel<BackupEvent>();
    channel.onmessage = onEvent;
    return invoke<void>("restore_database", { sessionId, runId, request, onEvent: channel });
  },
  listTransferProfiles: () => invoke<TransferProfile[]>("list_transfer_profiles"),
  /** Saves a profile, new or changed (by id); returns it without the secret key of its bucket. */
  saveTransferProfile: (profile: TransferProfile) => invoke<TransferProfile>("save_transfer_profile", { profile }),
  listCompareProfiles: () => invoke<CompareProfile[]>("list_compare_profiles"),
  /** Saves a comparison profile, new or changed (by id). */
  saveCompareProfile: (profile: CompareProfile) => invoke<CompareProfile>("save_compare_profile", { profile }),
  /** Refused while a scheduled task runs the comparison; returns the profiles left. */
  deleteCompareProfile: (id: string) => invoke<CompareProfile[]>("delete_compare_profile", { id }),
  /** Refused while a scheduled task runs the profile; returns the profiles left. */
  deleteTransferProfile: (id: string) => invoke<TransferProfile[]>("delete_transfer_profile", { id }),
  /** Runs a profile as its dialog would; cancelled with `cancelExport`. */
  runTransferProfile: (id: string, onEvent: (e: ExportEvent) => void) => {
    const channel = new Channel<ExportEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("run_transfer_profile", { id, onEvent: channel });
  },
  listSchedules: () => invoke<ScheduleView[]>("list_schedules"),
  /** Saves a task, new or changed; returns them all. */
  saveSchedule: (schedule: Schedule) => invoke<ScheduleView[]>("save_schedule", { schedule }),
  deleteSchedule: (id: string) => invoke<ScheduleView[]>("delete_schedule", { id }),
  /** Runs a task now; the list hears when it starts and ends (`schedules-changed`). */
  runScheduleNow: (id: string) => invoke<void>("run_schedule_now", { id }),
  timeZones: () => invoke<string[]>("time_zones"),
  /** `connectionIds` limits the entries to those connections, e.g. a project's. */
  searchHistory: (query: {
    connectionIds?: string[];
    text?: string;
    beforeId?: number;
    /** Only the app's entries, or only the agents'; both when left out. */
    origin?: HistoryOrigin | null;
    limit: number;
  }) =>
    invoke<HistoryEntry[]>("search_history", {
      connectionIds: query.connectionIds ?? null,
      text: query.text || null,
      beforeId: query.beforeId ?? null,
      origin: query.origin ?? null,
      limit: query.limit,
    }),
  deleteHistory: (id: number) => invoke<void>("delete_history", { id }),
  readTextFile: (path: string) => invoke<string>("read_text_file", { path }),
  writeTextFile: (path: string, contents: string) =>
    invoke<void>("write_text_file", { path, contents }),
  readClipboard: () => invoke<string>("read_clipboard"),
  /** Rows as column-major text arrays (`null` = SQL NULL). */
  fetchRows: async (jobId: number, offset: number, limit: number) => {
    const bytes = await invoke<ArrayBuffer>("fetch_rows", { jobId, offset, limit });
    const table = tableFromIPC(new Uint8Array(bytes));
    const columns: (string | null)[][] = [];
    for (let c = 0; c < table.numCols; c++) {
      columns.push(Array.from(table.getChildAt(c) ?? [], (v) => (v == null ? null : String(v))));
    }
    return { rows: table.numRows, columns };
  },
  /** Stored preferences as nested objects; see `settings.ts`. */
  getSettings: () => invoke<Record<string, unknown>>("get_settings"),
  /** `null` removes the key, restoring the default. */
  setSetting: (key: string, value: unknown) => invoke<void>("set_setting", { key, value }),
  /** The query log's entries that changed after revision `since` (0: all). */
  queryLog: (since: number) => invoke<{ entries: LogEntry[]; rev: number }>("query_log", { since }),
  clearQueryLog: () => invoke<void>("clear_query_log"),
  /** With `analyze` the statement runs, and its changes are rolled back. */
  explain: (sessionId: number, sql: string, analyze: boolean) => invoke<Explain>("explain", { sessionId, sql, analyze }),
  /** Reads a plan pasted or opened from a file; `source` `null` guesses whose it is. */
  readPlan: (document: string, source: PlanSource | null) => invoke<ReadPlan>("read_plan", { document, source }),
  serverSessions: (sessionId: number) => invoke<ServerSession[]>("server_sessions", { sessionId }),
  serverLocks: (sessionId: number) => invoke<ServerLock[]>("server_locks", { sessionId }),
  topQueries: (sessionId: number) => invoke<ServerQuery[]>("top_queries", { sessionId }),
  objectStatistics: (sessionId: number) => invoke<ObjectStatistics[]>("object_statistics", { sessionId }),
  serverParameters: (sessionId: number) => invoke<ServerParameter[]>("server_parameters", { sessionId }),
  serverMetrics: (sessionId: number) => invoke<ServerMetrics>("server_metrics", { sessionId }),
  /** Runs `operation` on table `schema.table`; returns what the server said, a line each. */
  maintainTable: (sessionId: number, schema: string, table: string, operation: Maintenance) =>
    invoke<string[]>("maintain_table", { sessionId, schema, table, operation }),
  listPrincipals: (sessionId: number) => invoke<Principal[]>("list_principals", { sessionId }),
  principalPrivileges: (sessionId: number, name: string, host: string | null) =>
    invoke<PrivilegeGrant[]>("principal_privileges", { sessionId, name, host }),
  securityOptions: (sessionId: number) => invoke<SecurityOptions>("security_options", { sessionId }),
  /** The statements of `change`, a password masked. */
  securityPreview: (sessionId: number, change: SecurityChange) =>
    invoke<string[]>("security_preview", { sessionId, change }),
  /** Runs `change` and returns its statements as shown (a password masked). */
  applySecurity: (sessionId: number, change: SecurityChange) =>
    invoke<string[]>("apply_security", { sessionId, change }),
  listDatabaseDetails: (sessionId: number) => invoke<DatabaseInfo[]>("list_database_details", { sessionId }),
  databaseOptions: (sessionId: number) => invoke<DatabaseOptions>("database_options", { sessionId }),
  /** The statements of `change`. */
  databasePreview: (sessionId: number, change: DatabaseChange) =>
    invoke<string[]>("database_preview", { sessionId, change }),
  /** Runs `change` and returns its statements. */
  applyDatabase: (sessionId: number, change: DatabaseChange) =>
    invoke<string[]>("apply_database", { sessionId, change }),
  endServerSession: (sessionId: number, id: string, how: EndSession) =>
    invoke<void>("end_server_session", { sessionId, id, how }),
  /** Whether the database can debug routines, and routine `schema.name(argument types)`. */
  debugRoutine: (sessionId: number, schema: string, name: string) =>
    invoke<DebugInfo>("debug_routine", { sessionId, schema, name }),
  /** Creates the debugger's extension; returns what the database can do then. */
  debugInstall: (sessionId: number) => invoke<DebugAvailability>("debug_install", { sessionId }),
  /** Calls routine `routine` (its id) on sessions of its own, stopped at its first statement. */
  debugStart: (sessionId: number, routine: string, args: DebugArgument[]) =>
    invoke<DebugStarted>("debug_start", { sessionId, routine, arguments: args }),
  debugStep: (debugId: number, step: DebugStep) => invoke<DebugState>("debug_step", { debugId, step }),
  debugContinue: (debugId: number) => invoke<DebugState>("debug_continue", { debugId }),
  debugSetBreakpoint: (debugId: number, routine: string, line: number, on: boolean) =>
    invoke<void>("debug_set_breakpoint", { debugId, routine, line, on }),
  debugStack: (debugId: number) => invoke<DebugFrame[]>("debug_stack", { debugId }),
  debugVariables: (debugId: number, frame: number) => invoke<DebugVariable[]>("debug_variables", { debugId, frame }),
  /** `value` `null` sets NULL. */
  debugSetVariable: (debugId: number, frame: number, name: string, line: number, value: string | null) =>
    invoke<void>("debug_set_variable", { debugId, frame, name, line, value }),
  debugSource: (debugId: number, routine: string) => invoke<string>("debug_source", { debugId, routine }),
  /** Aborts the call; `null` when it had ended already. */
  debugStop: (debugId: number) => invoke<DebugState | null>("debug_stop", { debugId }),
  objectDdl: (sessionId: number, object: ObjectTarget) => invoke<string>("object_ddl", { sessionId, object }),
  objectsDdl: (sessionId: number, objects: ObjectTarget[]) => invoke<ObjectDdl[]>("objects_ddl", { sessionId, objects }),
  objectProperties: (sessionId: number, object: ObjectTarget) =>
    invoke<Property[]>("object_properties", { sessionId, object }),
  listDatabases: (sessionId: number) => invoke<string[]>("list_databases", { sessionId }),
  /** Runs DDL or DML whose result is not shown; the affected rows when reported. */
  executeStatement: (sessionId: number, sql: string) => invoke<number | null>("execute_statement", { sessionId, sql }),
  /** `null` when the dialect has no such statement for the object. */
  generateSql: (driver: DriverKind, target: GenerateTarget, request: GenerateRequest) =>
    invoke<string | null>("generate_sql", { driver, target, request }),
  dialectSupport: (driver: DriverKind) => invoke<DialectSupport>("dialect_support", { driver }),
  tableDesign: (sessionId: number, schema: string, table: string) =>
    invoke<TableDesign>("table_design", { sessionId, schema, table }),
  /** The script from `original` to `design`, or creating `design` when `original` is null. */
  tableScript: (driver: DriverKind, schema: string, original: TableDesign | null, design: TableDesign) =>
    invoke<{ script: TableScript; sql: string }>("table_script", { driver, schema, original, design }),
  /** The statements that create the object `form` describes; fails with `invalid_form` and a message when the database cannot. */
  objectFormSql: (driver: DriverKind, schema: string, form: ObjectForm) =>
    invoke<string[]>("object_form_sql", { driver, schema, form }),
  /** `confirmed`: the dialog showed the script and the user agreed; a production connection refuses it otherwise. */
  applyTableScript: (sessionId: number, script: TableScript, confirmed: boolean) =>
    invoke<void>("apply_table_script", { sessionId, script, confirmed }),
  /** The tables of `schema` with their details: those in `tables`, or all when null. */
  schemaTables: (sessionId: number, schema: string, tables: string[] | null) =>
    invoke<SchemaTable[]>("schema_tables", { sessionId, schema, tables }),
  lintSchema: (sessionId: number, schema: string) => invoke<LintFinding[]>("lint_schema", { sessionId, schema }),
  /** The migrations of the project in `folder` against the history tables of `schema`. */
  migrationStatus: (sessionId: number, schema: string, folder: string) =>
    invoke<MigrationToolStatus[]>("migration_status", { sessionId, schema, folder }),
  /** The objects that differ between two schemas, each with its definition on both sides. */
  compareSchemaChanges: (sourceSession: number, sourceSchema: string, targetSession: number, targetSchema: string, detectRenames = false) =>
    invoke<SchemaChanges>("compare_schema_changes", { sourceSession, sourceSchema, targetSession, targetSchema, detectRenames }),
  /** The script that makes the target like the source for the objects in `selected` (ids of `compareSchemaChanges`) only. */
  schemaScript: (sourceSession: number, sourceSchema: string, targetSession: number, targetSchema: string, selected: string[], detectRenames = false) =>
    invoke<{ script: TableScript; sql: string }>("schema_script", { sourceSession, sourceSchema, targetSession, targetSchema, selected, detectRenames }),
  /** The script for the edits made on an ER diagram: the tables created or changed, and those dropped. */
  erdScript: (sessionId: number, schema: string, designs: TableDesign[], dropped: string[]) =>
    invoke<{ script: TableScript; sql: string }>("erd_script", { sessionId, schema, designs, dropped }),
  /** The rows that differ between two tables with the same key, and the statements that make the target like the source. */
  compareTableData: (sourceSession: number, source: TableRef, targetSession: number, target: TableRef, options: CompareOptions) =>
    invoke<DataDiff>("compare_table_data", { sourceSession, source, targetSession, target, options }),
  /** Each table of the source schema against the target's, matched by name, in foreign key order. */
  compareSchemaData: (sourceSession: number, sourceSchema: string, targetSession: number, targetSchema: string, options: CompareOptions) =>
    invoke<TableSyncSummary[]>("compare_schema_data", { sourceSession, sourceSchema, targetSession, targetSchema, options }),
  /** The statements that make the chosen tables of the target like the source's, in the order of the foreign keys. */
  schemaDataStatements: (
    sourceSession: number,
    sourceSchema: string,
    targetSession: number,
    targetSchema: string,
    tables: string[],
    options: CompareOptions,
  ) => invoke<SchemaStatements>("schema_data_statements", { sourceSession, sourceSchema, targetSession, targetSchema, tables, options }),
  /** Runs the statements on the target in one transaction, rolled back on the first error. */
  /** `confirmed`: the dialog showed the statements and the user agreed; a production connection refuses them otherwise. */
  applyDataSync: (targetSession: number, statements: string[], confirmed: boolean) =>
    invoke<{ done: number; warning: string | null }>("apply_data_sync", { targetSession, statements, confirmed }),
  /** Takes a snapshot of the schema's structure; nothing is stored if it is the same as the latest. */
  takeSchemaSnapshot: (sessionId: number, connectionId: string, database: string | null, schema: string, label: string | null) =>
    invoke<SnapshotTaken>("take_schema_snapshot", { sessionId, connectionId, database, schema, label }),
  /** Tells the agents subscribed to the connection's schema that it was refreshed. Best effort. */
  noteSchemaChange: (connectionId: string) => invoke<void>("note_schema_change", { connectionId }).catch(() => undefined),
  /** The snapshots of a schema, newest first. */
  listSchemaSnapshots: (connectionId: string, database: string | null, schema: string) =>
    invoke<SchemaSnapshot[]>("list_schema_snapshots", { connectionId, database, schema }),
  deleteSchemaSnapshot: (id: number) => invoke<void>("delete_schema_snapshot", { id }),
  /** The changes from snapshot `fromId` to another snapshot or to the schema now, with the script for them. */
  diffSchemaSnapshots: (fromId: number, to: SnapshotDiffTarget) => invoke<SchemaDiff>("diff_schema_snapshots", { fromId, to }),
  /** A comparison script as the text of a Flyway migration or a Liquibase changelog. */
  schemaChangelog: (driver: DriverKind, script: TableScript, format: ChangelogFormat, description: string, author: string, id: string) =>
    invoke<string>("schema_changelog", { driver, script, format, description, author, id }),
  /** The name of a Flyway versioned migration. */
  flywayFileName: (version: string, description: string) => invoke<string>("flyway_file_name", { version, description }),
  /** The UPDATE, INSERT and DELETE statements that saving `changes` would run. */
  previewChanges: (jobId: number, changes: TableChanges) =>
    invoke<string[]>("preview_changes", { jobId, changes }),
  /** Saves `changes` on the result's session, all or none; `undo` puts the rows back. */
  saveChanges: (jobId: number, changes: TableChanges) =>
    invoke<{ statements: number; undo: string }>("save_changes", { jobId, changes }),
  /** Loaded rows' values in full, not cut to one line like the grid's. With `columns`, only
   *  those columns of each row, in that order. */
  rowValues: (jobId: number, offset: number, limit: number, columns?: readonly number[]) =>
    invoke<(string | null)[][]>("row_values", { jobId, offset, limit, columns: columns ?? null }),
  /** The elements of a PostgreSQL array (or the fields of a composite value); `null` when
   *  the text is not one, e.g. a nested array. */
  /** `typeName` is the array's type (`box[]` separates its elements with `;`). */
  splitLiteral: (composite: boolean, typeName: string, text: string) =>
    invoke<(string | null)[] | null>("split_literal", { composite, typeName, text }),
  joinLiteral: (composite: boolean, typeName: string, items: (string | null)[]) =>
    invoke<string>("join_literal", { composite, typeName, items }),
  /** Loaded rows of a result in a clipboard format; `table` names the table in INSERTs. */
  copyRows: (
    jobId: number,
    offset: number,
    limit: number,
    columns: number[],
    format: CopyFormat,
    options: { header?: boolean; table?: string | null } = {},
  ) =>
    invoke<string>("copy_rows", {
      jobId,
      offset,
      limit,
      columns,
      format,
      header: options.header ?? false,
      table: options.table ?? null,
    }),
  /** A column's loaded values as SQL literals, `NULL` included. */
  sqlLiterals: (jobId: number, offset: number, limit: number, column: number) =>
    invoke<string[]>("sql_literals", { jobId, offset, limit, column }),
  /** A cell's raw bytes (UTF-8 text for non-binary columns); empty for NULL. */
  cellBytes: async (jobId: number, row: number, column: number) =>
    new Uint8Array(await invoke<ArrayBuffer>("cell_bytes", { jobId, row, column })),
  /** Writes a cell to `path`; with `decode`, a text cell holding a file (a `data:` URL,
   *  base64 or hex) is written as that file's bytes. */
  saveCell: (jobId: number, row: number, column: number, path: string, decode = false) =>
    invoke<void>("save_cell", { jobId, row, column, path, decode }),
  /** The file a cell holds, told from its bytes (a text cell: from what it decodes to);
   *  `null` for NULL and for anything else. */
  cellFile: (jobId: number, row: number, column: number) => invoke<CellFile | null>("cell_file", { jobId, row, column }),
  /** The file each cell of `column` holds in loaded rows `offset..offset + limit`. */
  columnFiles: (jobId: number, column: number, offset: number, limit: number) =>
    invoke<(CellFile | null)[]>("column_files", { jobId, column, offset, limit }),
  /** Writes the files of `column` in rows `offset..offset + limit` into `folder`, named from
   *  `nameColumn` (the row number without one); never replaces a file. */
  saveCellFiles: (jobId: number, column: number, offset: number, limit: number, folder: string, nameColumn: number | null) =>
    invoke<SavedFiles>("save_cell_files", { jobId, column, offset, limit, folder, nameColumn }),
  /** A file's size in bytes. */
  fileSize: (path: string) => invoke<number>("file_size", { path }),
  /** A file's contents for a data editor cell: hex for a binary column, else UTF-8 text
   *  (an `invalid_utf8` error otherwise). */
  readCellFile: (path: string, binary: boolean) => invoke<string>("read_cell_file", { path, binary }),
  /** Loaded cells containing `text`, ignoring case. */
  selectionStats: (jobId: number, offset: number, limit: number, columns: number[]) =>
    invoke<SelectionStats>("selection_stats", { jobId, offset, limit, columns }),
  /** Statistics of each of `columns` over loaded rows `offset..offset + limit`. */
  columnStats: (jobId: number, offset: number, limit: number, columns: number[]) =>
    invoke<ColumnStats[]>("column_stats", { jobId, offset, limit, columns }),
  /** The geometries in `columns` of loaded rows `offset..offset + limit`. */
  geometries: (jobId: number, offset: number, limit: number, columns: number[]) =>
    invoke<Geometries>("geometries", { jobId, offset, limit, columns }),
  /** Loaded rows by value of `columns`, most frequent first. */
  groupCounts: (jobId: number, columns: number[]) => invoke<GroupCounts>("group_counts", { jobId, columns }),
  searchRows: (jobId: number, text: string) => invoke<SearchResult>("search_rows", { jobId, text }),
  fetchAll: (jobId: number) => invoke<void>("fetch_all", { jobId }),
  cancelQuery: (jobId: number) => invoke<void>("cancel_query", { jobId }),
  closeQuery: (jobId: number) => invoke<void>("close_query", { jobId }),
  catalogEntries: (connectionId: string) => invoke<CatalogEntry[]>("catalog_entries", { connectionId }),
  saveCatalogEntry: (connectionId: string, key: CatalogKey, note: string, tags: string[]) =>
    invoke<CatalogEntry>("save_catalog_entry", { connectionId, key, note, tags }),
  catalogTags: (connectionId: string) => invoke<TagCount[]>("catalog_tags", { connectionId }),
  renameCatalogKey: (connectionId: string, from: CatalogKey, to: CatalogKey) =>
    invoke<void>("rename_catalog_key", { connectionId, from, to }),
  commentSql: (
    sessionId: number,
    schema: string,
    table: string,
    column: string | null,
    comment: string | null,
) => invoke<string>("comment_sql", { sessionId, schema, table, column, comment }),
  catalogDisplayColumns: (connectionId: string) =>
    invoke<DisplayColumn[]>("catalog_display_columns", { connectionId }),
  setCatalogDisplayColumn: (connectionId: string, key: CatalogKey, column: string | null) =>
    invoke<void>("set_catalog_display_column", { connectionId, key, column }),
  /** Where the `columns` of `schema.table` are used: views, routines and triggers of the schema,
   *  and the saved scripts of `project` on this connection or on none. */
  columnUsage: (sessionId: number, schema: string, table: string, columns: string[], project: string | null) =>
    invoke<ColumnUsage>("column_usage", { sessionId, schema, table, columns, project }),
  catalogSensitiveColumns: (connectionId: string) =>
    invoke<SensitiveColumn[]>("catalog_sensitive_columns", { connectionId }),
  setCatalogSensitive: (connectionId: string, key: CatalogKey, sensitive: boolean | null) =>
    invoke<void>("set_catalog_sensitive", { connectionId, key, sensitive }),
  /** Writes the documentation of `request.schemas`; cancelled with `cancelDocs`. */
  exportDocs: (
    sessionId: number,
    connectionId: string,
    database: string | null,
    request: DocsRequest,
    onEvent: (e: DocsEvent) => void,
  ) => {
    const channel = new Channel<DocsEvent>();
    channel.onmessage = onEvent;
    return invoke<number>("export_docs", { sessionId, connectionId, database, request, onEvent: channel });
  },
  cancelDocs: (exportId: number) => invoke<void>("cancel_docs", { exportId }),

  // Analysis (group M): column statistics
  /** The profile of `column` over the rows the result has loaded. */
  columnProfile: (jobId: number, column: number) => invoke<ColumnProfile>("column_profile", { jobId, column }),
  /** Profiles the first `maxRows` rows (all with `null`) of a table or view on a session. */
  tableProfile: (sessionId: number, schema: string, table: string, maxRows: number | null) =>
    invoke<TableProfile>("table_profile", { sessionId, schema, table, maxRows }),

  // Collaboration (group O): shared queries
  /** The links and `.platypus` file paths the app was started or reopened with, since the
   *  last call; the page asks again whenever `share-open` is emitted. */
  takePendingShares: () => invoke<string[]>("take_pending_shares"),

  // Analysis (group M): charts
  /** What `request` draws from the rows the result has loaded. */
  chartData: (jobId: number, request: ChartRequest) => invoke<ChartData>("chart_data", { jobId, request }),
  /** Writes bytes to a path picked in the save dialog, e.g. a chart as PNG. */
  writeBinaryFile: (path: string, bytes: Uint8Array) =>
    invoke<void>("write_binary_file", { path, bytes: Array.from(bytes) }),

  // Analysis (group M): SQL on results
  /** Loads every row of a result up to the memory limit; `onProgress` gets the rows loaded.
   *  True when they are all of its rows. Fails when the result is closed or reading fails. */
  fetchWhole: (jobId: number, onProgress: (rows: number) => void) => {
    const channel = new Channel<number>();
    channel.onmessage = onProgress;
    return invoke<boolean>("fetch_whole", { jobId, onProgress: channel });
  },
  /** Stops loading a result, keeping its rows; nothing for a closed result. */
  stopFetch: (jobId: number) => invoke<void>("stop_fetch", { jobId }),
  /** Copies the results into a new in-memory DuckDB; returns its temporary connection. */
  openResultDb: (name: string, tables: ResultTable[]) => invoke<OpenedResultDb>("open_result_db", { name, tables }),
  /** Copies the results again into the temporary connection's tables; why one lacks rows. */
  reloadResultDb: (connectionId: string, tables: ResultTable[]) =>
    invoke<ResultPartial | null>("reload_result_db", { connectionId, tables }),
  closeResultDb: (connectionId: string) => invoke<void>("close_result_db", { connectionId }),

  // Analysis (group M): query across databases
  /** Copies tables of live connections into a new in-memory DuckDB; returns its temporary
   *  connection and the tables loaded. A failing source fails the call, naming it. */
  openAcrossDb: (name: string, sources: AcrossSource[]) => invoke<OpenedAcross>("open_across_db", { name, sources }),
  /** Reads the sources again into the temporary connection's tables. */
  reloadAcrossDb: (connectionId: string, sources: AcrossSource[]) =>
    invoke<AcrossTable[]>("reload_across_db", { connectionId, sources }),
  // Analysis (group M): saved results
  /** Saves the rows result `jobId` has loaded as a Parquet file of the data folder. */
  saveResult: (jobId: number, origin: SavedResultOrigin) => invoke<SavedResult>("save_result", { jobId, origin }),
  /** The saved results, the latest first. */
  listSavedResults: () => invoke<SavedResult[]>("list_saved_results"),
  renameSavedResult: (id: string, name: string) => invoke<SavedResult>("rename_saved_result", { id, name }),
  deleteSavedResult: (id: string) => invoke<void>("delete_saved_result", { id }),
  /** Reads a saved result into an in-memory DuckDB; no connection to its database needed.
   *  `name` is the temporary connection's. */
  openSavedResult: (id: string, name: string) => invoke<OpenedSavedResult>("open_saved_result", { id, name }),

  // Analysis (group M): compare with the previous run
  /** Keeps the loaded rows of the result a run of the same statement replaces. */
  keepPreviousRun: (sessionId: number, jobId: number) => invoke<void>("keep_previous_run", { sessionId, jobId }),
  forgetPreviousRun: (sessionId: number) => invoke<void>("forget_previous_run", { sessionId }),
  /** The differences from the kept run to result `jobId`, by the `key` columns when given. */
  diffPrevious: (sessionId: number, jobId: number, key: number[] | null) =>
    invoke<Diff>("diff_previous", { sessionId, jobId, key }),

  // Group O: WebAssembly plugins
  /** The installed plugins, by id. */
  pluginsList: () => invoke<InstalledPlugin[]>("plugins_list"),
  /** Reads a package (a folder or a `.zip`) for the user to review before installing it. */
  pluginInspect: (path: string) => invoke<InspectedPlugin>("plugin_inspect", { path }),
  /** Installs a package, approving the permissions of its manifest; refused when the package is
   *  no longer the one reviewed (`hash` from `pluginInspect`). */
  pluginInstall: (path: string, hash: string) => invoke<InstalledPlugin>("plugin_install", { path, hash }),
  pluginSetEnabled: (id: string, enabled: boolean) => invoke<void>("plugin_set_enabled", { id, enabled }),
  /** Removes a plugin; the values of its settings page stay with `keepSettings`, its secrets never. */
  pluginRemove: (id: string, keepSettings = false) => invoke<void>("plugin_remove", { id, keepSettings }),
  /** The bytes of a font of a plugin's theme (`ui`, `mono`). */
  pluginThemeFont: (id: string, usage: string) => invoke<ArrayBuffer>("plugin_theme_font", { id, usage }),
  /** The catalog of the index the user set; empty, contacting nothing, without one. */
  pluginCatalogFetch: () => invoke<CatalogView>("plugin_catalog_fetch"),
  pluginCatalogUrl: () => invoke<string>("plugin_catalog_url"),
  pluginCatalogSetUrl: (url: string) => invoke<string>("plugin_catalog_set_url", { url }),
  pluginCatalogKeys: () => invoke<TrustedPluginKey[]>("plugin_catalog_keys"),
  pluginCatalogTrust: (name: string, key: string) => invoke<TrustedPluginKey[]>("plugin_catalog_trust", { name, key }),
  pluginCatalogUntrust: (key: string) => invoke<TrustedPluginKey[]>("plugin_catalog_untrust", { key }),
  /** Downloads and checks a package for the review; a package with no valid signature is refused
   *  (kind `plugin_unsigned`) unless the user confirmed `allowUnsigned`. */
  pluginCatalogPrepare: (entry: CatalogEntry, allowUnsigned: boolean, allowDowngrade: boolean) =>
    invoke<PreparedPlugin>("plugin_catalog_prepare", { entry, allowUnsigned, allowDowngrade }),
  pluginCatalogInstall: (ticket: string, hash: string) => invoke<InstalledPlugin>("plugin_catalog_install", { ticket, hash }),
  pluginCatalogDiscard: (ticket: string) => invoke<void>("plugin_catalog_discard", { ticket }),
  /** Runs a plugin's action on the context of its scope; the page applies the outcome. */
  pluginRunAction: (plugin: string, action: string, context: unknown) =>
    invoke<PluginOutcome>("plugin_run_action", { plugin, action, context }),
  /** What the fields of a plugin's settings page hold; a secret only says if it is set. */
  pluginSettings: (id: string) => invoke<PluginSettingState[]>("plugin_settings", { id }),
  /** Saves a value of a plugin's settings page; `null` goes back to the default. */
  pluginSetSetting: (id: string, key: string, value: string | number | boolean | null) =>
    invoke<void>("plugin_set_setting", { id, key, value }),
  /** Where a document of a plugin is, for its frame; refused without the `tabs` permission. */
  pluginFrameUrl: (plugin: string, document: string) => invoke<string>("plugin_frame_url", { plugin, document }),
  /** What a plugin's frame asks, checked again by the backend. */
  pluginFrameRequest: (plugin: string, request: { name: string; params: unknown }) =>
    invoke<unknown>("plugin_frame_request", { plugin, request }),
  /** The values of a plugin's computed column for a batch of rows, as the grid shows them. */
  pluginGridColumn: (plugin: string, extension: string, columns: PluginGridColumn[], rows: (string | null)[][]) =>
    invoke<PluginGridValue[]>("plugin_grid_column", { plugin, extension, columns, rows }),
  /** How a plugin's renderer draws a batch of a column's values, as the grid shows them. */
  pluginGridRender: (plugin: string, extension: string, column: PluginGridColumn, values: string[]) =>
    invoke<PluginGridRendered[]>("plugin_grid_render", { plugin, extension, column, values }),
  /** Runs a plugin's command on a cell, as the grid shows it. */
  pluginGridAction: (plugin: string, extension: string, column: PluginGridColumn, value: string | null) =>
    invoke<PluginOutcome>("plugin_grid_action", { plugin, extension, column, value }),
};

// Group O: WebAssembly plugins (`platypus-plugins`)
export interface PluginPermissions {
  /** Hosts the plugin may send HTTP requests to (`*.example.com` for subdomains). */
  http: string[];
  clipboard: boolean;
  /** Runs on the app's events. */
  hooks: boolean;
  /** Shows its own documents in tabs and side panels. */
  tabs: boolean;
  /** Adds to the result grid. */
  grid: boolean;
}

/** A result column as a plugin's grid extension sees it; a masked one's values come as dots. */
export interface PluginGridColumn {
  name: string;
  type: string;
  masked: boolean;
}

export type PluginGridValue = { text: string | null } | { error: string };

/** How to draw a cell: all a renderer can say. */
export interface PluginGridCell {
  text?: string;
  color?: string;
  background?: string;
  hint?: string;
  strike?: boolean;
}

export type PluginGridRendered = { cell: PluginGridCell | null } | { error: string };

export type PluginHookEvent = "before_query" | "after_query" | "on_connect" | "before_save";

/** One field of a plugin's settings page, in the plugin's own language. */
export interface PluginSettingField {
  key: string;
  label: string;
  description?: string;
  type: "text" | "number" | "boolean" | "choice" | "secret";
  default?: string | number | boolean;
  options?: { value: string; label: string }[];
  min?: number;
  max?: number;
}

/** What a field of a settings page holds: `value` is never a secret. */
export interface PluginSettingState {
  key: string;
  value: string | number | boolean | null;
  set: boolean;
}

interface PluginDocument {
  title: string;
  /** The HTML document, a path inside the package. */
  entry: string;
}

interface PluginGridExtension {
  id: string;
  title: string;
  types?: string[];
}

export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  author: string;
  description: string;
  api: number;
  kinds: ("actions" | "driver" | "theme" | "hooks" | "tabs" | "panels" | "grid")[];
  permissions: PluginPermissions;
  // ABI 2: left out when empty.
  hooks?: PluginHookEvent[];
  tabs?: (PluginDocument & { kind: string })[];
  panels?: (PluginDocument & { id: string })[];
  grid?: { columns?: PluginGridExtension[]; renderers?: PluginGridExtension[]; actions?: PluginGridExtension[] };
  settings?: PluginSettingField[];
  theme?: { name: string; light?: Record<string, string>; dark?: Record<string, string>; fonts?: Record<string, string> };
}

export type PluginActionScope = "editor" | "grid" | "navigator.object";

export interface PluginActionInfo {
  id: string;
  /** In the plugin's own language: not translated. */
  title: string;
  scope: PluginActionScope;
  shortcut?: string | null;
}

export interface PluginDescription {
  actions: PluginActionInfo[];
  driver: { name: string; metadata: boolean } | null;
}

export interface InstalledPlugin {
  manifest: PluginManifest;
  enabled: boolean;
  approved: PluginPermissions;
  description: PluginDescription;
  /** Its files are missing or not its own: only its name and version are known, and it can only
   *  be removed. */
  broken: boolean;
}

/** One plugin of a catalog's index. */
export interface CatalogEntry {
  id: string;
  name: string;
  version: string;
  author?: string;
  description?: string;
  url: string;
  sha256: string;
  signature?: string;
}

export interface CatalogItem {
  entry: CatalogEntry;
  /** The version installed, if any. */
  installed: string | null;
  status: "new" | "update" | "current" | "older";
}

export interface CatalogView {
  url: string;
  items: CatalogItem[];
  /** The entries of the index that were left out, and why. */
  problems: { id: string | null; reason: string }[];
}

export interface TrustedPluginKey {
  name: string;
  key: string;
}

/** A package that passed the catalog's checks and waits for the user's review. */
export interface PreparedPlugin {
  ticket: string;
  inspected: InspectedPlugin;
  signature: { state: "verified"; key: string } | { state: "unsigned"; reason: string };
}

export interface InspectedPlugin {
  manifest: PluginManifest;
  description: PluginDescription;
  /** The installed version it replaces. */
  replaces: string | null;
  /** What it asks beyond what was approved for that version: installing approves it. */
  added: PluginPermissions;
  /** The package's hash, given back to `pluginInstall` so that what is installed is what was reviewed. */
  hash: string;
  /** The installed version has another signer (a trusted key's name, `null` for none): installing
   *  clears the plugin's secrets and what its pages keep. */
  signer_change: { from: string | null; to: string | null } | null;
}

/** What the app does with an action's result. */
export type PluginOutcome =
  | { kind: "replace"; text: string }
  | { kind: "new_tab"; text: string }
  | { kind: "copy"; text: string }
  | { kind: "message"; text: string }
  | { kind: "none" };
