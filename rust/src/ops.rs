//! 引擎操作层：`arch-grower <命令>` 的每个子命令都落在这里。
//!
//! 这一层只做「读图 → 校验 → 改 JSON → 落盘」，不碰参数解析，也不打印。
//! 拆分前是单个 1907 行的文件，加节点、连边、初始化、记录查询全挤在一起；
//! 现按职责拆成子模块，本文件只保留门面（re-export），
//! 对外的 `ops::xxx` 路径与拆分前完全一致。
//!
//! - [`node`]：加节点、折叠、验证、改状态
//! - [`edge`]：连接、断开、设契约
//! - [`init`]：init
//! - [`records`]：墓园、事实、配置、待决列表
//! - [`common`]：上面几个模块共用的内部辅助

pub mod common;
pub mod edge;
pub mod init;
pub mod node;
pub mod records;

pub use common::{config_show, open_list};
pub use edge::{
    connect, disconnect, set_edge_contract, validate_edge_kind, ConnectArgs, DisconnectArgs,
    SetEdgeContractArgs,
};
pub use init::{init, InitArgs};
pub use node::{
    add_node, check_spec, collapse, open_add, open_resolve, set_node_state, validate_role, verify,
    AddNodeArgs, CollapseArgs, OpenAddArgs, OpenResolveArgs, SetNodeStateArgs, VerifyArgs,
    SPEC_MAX_CHARS,
};
pub use records::{config_set, facts, graveyard_add, ConfigSetArgs, GraveyardAddArgs};
