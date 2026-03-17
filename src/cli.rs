use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Parser, Debug)]
#[command(name = "arborist")]
#[command(about = "Manage Firefox trees for agent-driven workflows")]
#[command(after_long_help = r#"Quick Command Map

Trees
  arborist trees list
  arborist trees status
  arborist trees reserve --tree <name> [--owner <name>] [--purpose <text>]
  arborist trees release --tree <name> [--owner <name>] [--note <text>]
  arborist trees find <BUG|PHABID> [--tree <name>] [--max-commits <n>]

Probe (connectivity/auth checks)
  arborist probe phab-whoami
  arborist probe bugzilla-whoami
  arborist probe github-whoami

Bugzilla
  arborist bugzilla summary --bug <id> [--source auto|api|mcp]

Phabricator
  arborist phab review-summary --revision D<id> [--source auto|api|mcp]

Bug Workflow
  arborist bug start --bug <id> [--tree <name>] [--owner <name>] [--purpose <text>]
  arborist bug resume --bug <id> [--tree <name>] [--owner <name>]
  arborist bug status [--bug <id>]

Todo Aggregation
  arborist todo next [--limit <n>] [--phab-user <user>] [--bugzilla-email <email>]
                     [--only all|land|review|needinfo]

Shell Integration
  arborist shell init [--shell zsh|bash]
  arborist shell install [--shell zsh|bash] [--rc-file <path>]

Global Flags
  --json       Machine-readable output for automation
  --db         Override sqlite state DB path
  --trees-dir  Override tree discovery root (default: ~/src/trees)

Tip
  Run '<group> --help' for focused details, e.g.:
  arborist todo --help
  arborist bug --help
"#)]
pub struct Cli {
    #[arg(long, global = true)]
    pub json: bool,

    #[arg(long, global = true)]
    pub db: Option<PathBuf>,

    #[arg(long, global = true)]
    pub trees_dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    Trees(TreesCmd),
    Probe(ProbeCmd),
    Bugzilla(BugzillaCmd),
    Phab(PhabCmd),
    Bug(BugCmd),
    Todo(TodoCmd),
    Auth(AuthCmd),
    Land(LandCmd),
    Shell(ShellCmd),
}

#[derive(Subcommand, Debug)]
pub enum TreesSubcommands {
    List,
    Status,
    Reserve(ReserveArgs),
    Release(ReleaseArgs),
    #[command(name = "find")]
    Find(FindArgs),
}

#[derive(Args, Debug)]
pub struct TreesCmd {
    #[command(subcommand)]
    pub command: TreesSubcommands,
}

#[derive(Args, Debug)]
pub struct ReserveArgs {
    #[arg(long)]
    pub tree: String,
    #[arg(long)]
    pub owner: Option<String>,
    #[arg(long)]
    pub purpose: Option<String>,
}

#[derive(Args, Debug)]
pub struct ReleaseArgs {
    #[arg(long)]
    pub tree: String,
    #[arg(long)]
    pub owner: Option<String>,
    #[arg(long)]
    pub note: Option<String>,
}

#[derive(Args, Debug)]
pub struct FindArgs {
    #[arg(value_name = "BUG|PHABID")]
    pub query: String,
    #[arg(long)]
    pub tree: Option<String>,
    #[arg(long, default_value_t = 800)]
    pub max_commits: usize,
    #[arg(long)]
    pub shell_cd: bool,
}

#[derive(Subcommand, Debug)]
pub enum ProbeSubcommands {
    PhabWhoami,
    BugzillaWhoami,
    GithubWhoami,
}

#[derive(Args, Debug)]
pub struct ProbeCmd {
    #[command(subcommand)]
    pub command: ProbeSubcommands,
}

#[derive(Subcommand, Debug)]
pub enum BugzillaSubcommands {
    Summary(BugzillaSummaryArgs),
}

#[derive(Args, Debug)]
pub struct BugzillaCmd {
    #[command(subcommand)]
    pub command: BugzillaSubcommands,
}

#[derive(Subcommand, Debug)]
pub enum PhabSubcommands {
    ReviewSummary(PhabReviewSummaryArgs),
    Submit(PhabSubmitArgs),
}

#[derive(Args, Debug)]
pub struct PhabCmd {
    #[command(subcommand)]
    pub command: PhabSubcommands,
}

#[derive(Subcommand, Debug)]
pub enum BugSubcommands {
    Start(BugStartArgs),
    Resume(BugResumeArgs),
    Status(BugStatusArgs),
}

#[derive(Args, Debug)]
pub struct BugCmd {
    #[command(subcommand)]
    pub command: BugSubcommands,
}

#[derive(Args, Debug)]
pub struct BugStartArgs {
    #[arg(long)]
    pub bug: String,
    #[arg(long)]
    pub tree: Option<String>,
    #[arg(long)]
    pub owner: Option<String>,
    #[arg(long)]
    pub purpose: Option<String>,
}

#[derive(Args, Debug)]
pub struct BugResumeArgs {
    #[arg(long)]
    pub bug: String,
    #[arg(long)]
    pub tree: Option<String>,
    #[arg(long)]
    pub owner: Option<String>,
}

#[derive(Args, Debug)]
pub struct BugStatusArgs {
    #[arg(long)]
    pub bug: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum TodoSubcommands {
    Next(TodoNextArgs),
}

#[derive(Args, Debug)]
pub struct TodoCmd {
    #[command(subcommand)]
    pub command: TodoSubcommands,
}

#[derive(Subcommand, Debug)]
pub enum AuthSubcommands {
    Lando(AuthLandoCmd),
}

#[derive(Args, Debug)]
pub struct AuthCmd {
    #[command(subcommand)]
    pub command: AuthSubcommands,
}

#[derive(Subcommand, Debug)]
pub enum AuthLandoSubcommands {
    ImportFirefoxCookies,
    ImportCookieHeader(AuthLandoImportCookieHeaderArgs),
    Status,
    Clear,
}

#[derive(Args, Debug)]
pub struct AuthLandoCmd {
    #[command(subcommand)]
    pub command: AuthLandoSubcommands,
}

#[derive(Args, Debug)]
pub struct AuthLandoImportCookieHeaderArgs {
    #[arg(long)]
    pub cookie_header: String,
}

#[derive(Subcommand, Debug)]
pub enum LandSubcommands {
    Status(LandStatusArgs),
}

#[derive(Args, Debug)]
pub struct LandCmd {
    #[command(subcommand)]
    pub command: Option<LandSubcommands>,
    #[arg(value_name = "START_REV")]
    pub start_rev: Option<String>,
    #[arg(value_name = "END_REV")]
    pub end_rev: Option<String>,
    #[arg(long)]
    pub tree: Option<String>,
    #[arg(long)]
    pub path: Option<PathBuf>,
    #[arg(long, default_value = "autoland@origin")]
    pub destination: String,
    #[arg(long)]
    pub queue: bool,
    #[arg(long)]
    pub upstream: Option<String>,
    #[arg(long)]
    pub interactive: bool,
    #[arg(long)]
    pub force: bool,
}

#[derive(Args, Debug)]
pub struct LandStatusArgs {
    #[arg(long)]
    pub job: Option<i64>,
    #[arg(long)]
    pub revision: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum ShellSubcommands {
    Init(ShellInitArgs),
    Install(ShellInstallArgs),
}

#[derive(Args, Debug)]
pub struct ShellCmd {
    #[command(subcommand)]
    pub command: ShellSubcommands,
}

#[derive(Clone, Debug, ValueEnum)]
pub enum ShellKind {
    Zsh,
    Bash,
}

#[derive(Args, Debug)]
pub struct ShellInitArgs {
    #[arg(long, value_enum)]
    pub shell: Option<ShellKind>,
}

#[derive(Args, Debug)]
pub struct ShellInstallArgs {
    #[arg(long, value_enum)]
    pub shell: Option<ShellKind>,
    #[arg(long)]
    pub rc_file: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct TodoNextArgs {
    #[arg(long, default_value_t = 20)]
    pub limit: usize,
    #[arg(long, default_value = "padenot")]
    pub phab_user: String,
    #[arg(long, default_value = "padenot@mozilla.com")]
    pub bugzilla_email: String,
    #[arg(long, value_enum, default_value = "all")]
    pub only: TodoOnly,
}

#[derive(Clone, Debug, ValueEnum)]
pub enum TodoOnly {
    All,
    Land,
    Review,
    Needinfo,
}

#[derive(Clone, Debug, ValueEnum)]
pub enum DataSource {
    Auto,
    Api,
    Mcp,
}

#[derive(Args, Debug)]
pub struct BugzillaSummaryArgs {
    #[arg(long)]
    pub bug: i64,
    #[arg(long, value_enum, default_value = "auto")]
    pub source: DataSource,
}

#[derive(Args, Debug)]
pub struct PhabReviewSummaryArgs {
    #[arg(long)]
    pub revision: String,
    #[arg(long, value_enum, default_value = "auto")]
    pub source: DataSource,
}

#[derive(Args, Debug)]
pub struct PhabSubmitArgs {
    #[arg(value_name = "START_REV")]
    pub start_rev: Option<String>,
    #[arg(value_name = "END_REV")]
    pub end_rev: Option<String>,
    #[arg(long)]
    pub tree: Option<String>,
    #[arg(long)]
    pub path: Option<PathBuf>,
    #[arg(long)]
    pub message: Option<String>,
    #[arg(long)]
    pub interactive: bool,
    #[arg(long)]
    pub force: bool,
    #[arg(long)]
    pub single: bool,
    #[arg(long)]
    pub upstream: Option<String>,
}
