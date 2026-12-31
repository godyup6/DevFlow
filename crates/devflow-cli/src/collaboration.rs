use clap::Args;
use devflow_core::{Delegation, Mailbox, Ownership, Result, Store};
use serde_json::Value;
use std::{
    env, thread,
    time::{Duration, Instant},
};

#[derive(Args)]
pub struct Delegate {
    #[arg(long)]
    run: String,
    /// 工作流内的执行者 ID。listener 模式使用监听器的 Agent 名称
    #[arg(long)]
    to: String,
    #[arg(long,value_parser=["native","independent"])]
    source: String,
    #[arg(long,default_value="manual",value_parser=["manual","listener","cli"])]
    mode: String,
    #[arg(long,value_parser=devflow_runner::PROVIDERS)]
    provider: Option<String>,
    /// 子代理无法访问 CLI 时由直属上级代领、代报
    #[arg(long)]
    via_parent: bool,
    /// 执行者可用的能力，例如 build,test
    #[arg(long, value_delimiter = ',')]
    capability: Vec<String>,
    /// 由已有执行者继续委派时提供上级任务的当前租约
    #[arg(long, requires = "parent_generation")]
    parent_attempt: Option<String>,
    #[arg(long, requires = "parent_attempt")]
    parent_generation: Option<u64>,
    /// 转派时提供当前委派 ID
    #[arg(long)]
    replace: Option<String>,
    #[arg(long, requires = "next")]
    summary: Option<String>,
    #[arg(long, requires = "summary")]
    next: Option<String>,
    #[arg(long)]
    request_id: String,
}

impl Delegate {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        let spec = Delegation {
            run: self.run,
            to: self.to,
            source: self.source,
            mode: self.mode,
            provider: self.provider,
            via_parent: self.via_parent,
            capabilities: self.capability,
            parent: self
                .parent_attempt
                .zip(self.parent_generation)
                .map(|(attempt, generation)| Ownership {
                    attempt,
                    generation,
                }),
            replace: self.replace,
            summary: self.summary,
            next: self.next,
        };
        let receipt = store.delegate(&self.request_id, &spec)?;
        if spec.mode == "cli" {
            // The receipt describes the committed assignment. The worker may
            // already have finished by the time the caller retries this ID.
            devflow_runner::dispatch_pending(store, &env::current_exe()?, &mut receipt.clone());
        }
        Ok(receipt)
    }
}

#[derive(Args)]
struct Address {
    #[arg(long)]
    workflow: String,
    /// 总 Agent 用 main
    #[arg(long, default_value = "main")]
    agent: String,
}

impl From<Address> for Mailbox {
    fn from(value: Address) -> Self {
        Self {
            workflow: value.workflow,
            agent: value.agent,
        }
    }
}

#[derive(Args)]
pub struct Inbox {
    #[command(flatten)]
    address: Address,
    /// 限定消息来源或收件运行
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value_t = 0)]
    after: u64,
    #[arg(long, default_value_t = 50)]
    limit: u32,
    /// 包含已确认消息
    #[arg(long)]
    all: bool,
    /// 等待新消息或失效租约，单位为秒
    #[arg(long,default_value_t=0,value_parser=clap::value_parser!(u64).range(0..=3600))]
    timeout: u64,
}

impl Inbox {
    pub fn execute(self, store: &Store) -> Result<Value> {
        let address = self.address.into();
        let deadline = Instant::now() + Duration::from_secs(self.timeout);
        loop {
            let mut result = store.inbox(
                &address,
                self.run.as_deref(),
                self.after,
                self.all,
                self.limit,
            )?;
            let empty = result["messages"][0].is_null() && result["expired"][0].is_null();
            if !empty || Instant::now() >= deadline {
                result["timedOut"] = Value::Bool(empty && self.timeout > 0);
                return Ok(result);
            }
            thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(500)),
            );
        }
    }
}

#[derive(Args)]
pub struct Acknowledge {
    #[command(flatten)]
    address: Address,
    #[arg(long)]
    message: String,
    /// 同时回复原发送方
    #[arg(long)]
    reply: Option<String>,
    #[arg(long)]
    request_id: String,
}

impl Acknowledge {
    pub fn execute(self, store: &mut Store) -> Result<Value> {
        store.acknowledge_as(
            &self.request_id,
            &self.address.into(),
            &self.message,
            self.reply.as_deref(),
            devflow_runner::session::identity().ok().as_ref(),
        )
    }
}
