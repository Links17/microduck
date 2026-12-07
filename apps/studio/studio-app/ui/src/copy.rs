//! Static zh/en copy for the shell.
//!
//! Chinese is the default because the interface this matrix is matching ships
//! Chinese first; English is the toggle. `studio_core::Locale` is the single
//! definition of which locales exist.

use studio_core::Locale;

/// One panel's labels and placeholder body.
#[derive(Clone, Copy)]
pub struct PanelText {
    pub name: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub action: &'static str,
    pub empty_title: &'static str,
    pub empty_body: &'static str,
    pub facts: [(&'static str, &'static str); 3],
}

/// Everything the shell renders, localized.
#[derive(Clone, Copy)]
pub struct Catalog {
    pub product: &'static str,
    pub tagline: &'static str,
    pub skeleton: &'static str,
    pub navigation: &'static str,
    pub language: &'static str,
    pub theme: &'static str,
    pub light: &'static str,
    pub dark: &'static str,
    pub action_note: &'static str,
    pub footer: &'static str,
    pub panels: [PanelText; 5],
}

pub fn catalog(locale: Locale) -> Catalog {
    match locale {
        Locale::Zh => ZH,
        Locale::En => EN,
    }
}

const ZH: Catalog = Catalog {
    product: "Microduck Studio",
    tagline: "桌面工作台",
    skeleton: "界面骨架",
    navigation: "主导航",
    language: "语言",
    theme: "主题",
    light: "浅色",
    dark: "深色",
    action_note: "此操作将在后续里程碑接入。",
    footer: "原型界面 · 仅含占位内容",
    panels: [
        PanelText {
            name: "连接",
            title: "连接一只机器鸭",
            summary: "通过局域网、蓝牙或开发机的本地通道发现并连接机器鸭。连接后，状态会在整个工作台中保持一致。",
            action: "开始连接",
            empty_title: "尚未连接",
            empty_body: "选择发现到的机器鸭，或手动输入开发机通道。",
            facts: [("通道", "自动"), ("状态", "空闲"), ("最近会话", "无")],
        },
        PanelText {
            name: "仿真",
            title: "在仿真中试跑",
            summary: "在 MuJoCo 中加载场景与策略，观察步态、控制频率与视频输出。",
            action: "打开仿真",
            empty_title: "尚未选择场景",
            empty_body: "从资产库选择场景，或导入 CSV、NPZ、XML 输入。",
            facts: [("运行时", "按需安装"), ("场景", "未选择"), ("状态", "空闲")],
        },
        PanelText {
            name: "训练",
            title: "训练一份策略",
            summary: "在本机 NVIDIA 主机或通过 SSH 的远程主机上启动训练任务，并跟踪奖励曲线与检查点。",
            action: "新建训练",
            empty_title: "没有训练任务",
            empty_body: "选择任务、主机与检查点节奏后开始。",
            facts: [("主机", "本机"), ("任务", "未选择"), ("检查点", "0")],
        },
        PanelText {
            name: "模型",
            title: "模型库",
            summary: "导入检查点与 ONNX 模型，查看出处、SHA256 与导出状态。",
            action: "导入模型",
            empty_title: "模型库为空",
            empty_body: "导入一个检查点，或从训练结果中保存。",
            facts: [("模型", "0"), ("已导出", "0"), ("已发布", "0")],
        },
        PanelText {
            name: "部署",
            title: "部署到机器鸭",
            summary: "确认策略出处与 SHA256，然后通过机器人的策略通道安装并切换。",
            action: "准备部署",
            empty_title: "没有可部署的目标",
            empty_body: "先连接一只机器鸭，再选择要部署的模型。",
            facts: [("目标", "未连接"), ("策略", "未选择"), ("状态", "待确认")],
        },
    ],
};

const EN: Catalog = Catalog {
    product: "Microduck Studio",
    tagline: "Desktop workbench",
    skeleton: "Shell skeleton",
    navigation: "Main navigation",
    language: "Language",
    theme: "Theme",
    light: "Light",
    dark: "Dark",
    action_note: "This action arrives in a later milestone.",
    footer: "Prototype shell · static placeholders only",
    panels: [
        PanelText {
            name: "Connect",
            title: "Connect a duck",
            summary: "Discover and connect a duck over the LAN, Bluetooth, or a developer machine's local channel. Once connected, its state stays in sync across the workbench.",
            action: "Connect",
            empty_title: "No duck connected",
            empty_body: "Pick a discovered duck, or enter a developer channel by hand.",
            facts: [
                ("Channel", "Automatic"),
                ("State", "Idle"),
                ("Last session", "None"),
            ],
        },
        PanelText {
            name: "Simulate",
            title: "Try it in simulation",
            summary: "Load a scene and a policy in MuJoCo to watch gait, control rate, and video output.",
            action: "Open simulation",
            empty_title: "No scene selected",
            empty_body: "Choose a scene from the asset library, or import CSV, NPZ, or XML input.",
            facts: [
                ("Runtime", "On demand"),
                ("Scene", "Not selected"),
                ("State", "Idle"),
            ],
        },
        PanelText {
            name: "Train",
            title: "Train a policy",
            summary: "Launch a training job on a local NVIDIA host or a remote host over SSH, then follow reward curves and checkpoints.",
            action: "New training",
            empty_title: "No training jobs",
            empty_body: "Pick a task, a host, and a checkpoint cadence to begin.",
            facts: [
                ("Host", "Local"),
                ("Task", "Not selected"),
                ("Checkpoints", "0"),
            ],
        },
        PanelText {
            name: "Models",
            title: "Model library",
            summary: "Import checkpoints and ONNX models, and review provenance, SHA256, and export status.",
            action: "Import model",
            empty_title: "The library is empty",
            empty_body: "Import a checkpoint, or save one from a training run.",
            facts: [("Models", "0"), ("Exported", "0"), ("Published", "0")],
        },
        PanelText {
            name: "Deploy",
            title: "Deploy to a duck",
            summary: "Confirm the policy's provenance and SHA256, then install and switch it over the duck's policy channel.",
            action: "Prepare deploy",
            empty_title: "Nothing to deploy yet",
            empty_body: "Connect a duck first, then choose the model to deploy.",
            facts: [
                ("Target", "Not connected"),
                ("Policy", "Not selected"),
                ("State", "Needs review"),
            ],
        },
    ],
};
