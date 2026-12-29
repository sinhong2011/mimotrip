//! Desktop UI language. The IPC values match desktop/language.blood.
//! Only the supervisor writes the preference. No profile or credentials are stored.
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

pub(crate) const LANGUAGE: u64 = 99001;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
#[repr(u8)]
pub(crate) enum Language {
    #[default]
    Hant = 0,
    Hans = 1,
    En = 2,
}

impl Language {
    pub(crate) fn from_index(index: usize) -> Option<Self> {
        [Self::Hant, Self::Hans, Self::En].get(index).copied()
    }

    fn tag(self) -> &'static str {
        self.pick("zh-Hant", "zh-Hans", "en")
    }

    fn read(file: &Path) -> Self {
        let Ok(bytes) = fs::read(file) else {
            return Self::default();
        };
        [Self::Hant, Self::Hans, Self::En]
            .into_iter()
            .find(|lang| bytes == lang.tag().as_bytes())
            .unwrap_or_default()
    }

    pub(crate) fn load() -> Self {
        crate::vault::components_root()
            .map(|dir| Self::read(&dir.with_file_name("language")))
            .unwrap_or_default()
    }

    fn write(self, file: &Path) -> io::Result<()> {
        let mut pending =
            tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        pending.write_all(self.tag().as_bytes())?;
        pending.persist(file)?;
        Ok(())
    }

    pub(crate) fn save(self) -> Result<(), String> {
        self.write(&crate::vault::components_root()?.with_file_name("language"))
            .map_err(|_| {
                self.pick(
                    "無法保存語言設定",
                    "无法保存语言设置",
                    "Could not save the language setting",
                )
                .to_owned()
            })
    }

    pub(crate) fn pick<'a>(self, hant: &'a str, hans: &'a str, en: &'a str) -> &'a str {
        match self {
            Self::Hant => hant,
            Self::Hans => hans,
            Self::En => en,
        }
    }

    pub(crate) fn core(self, selection: mimo_engine::Selection) -> &'static str {
        if selection.index() == 0 {
            self.pick("自動選擇", "自动选择", "Automatic")
        } else {
            selection.label()
        }
    }

    pub(crate) fn menu(self) -> MenuText {
        MenuText {
            open: self.pick("開啟 MimoTrip", "打开 MimoTrip", "Open MimoTrip"),
            start: self.pick("啟動代理", "启动代理", "Start proxy"),
            stop: self.pick("停止代理", "停止代理", "Stop proxy"),
            running: self.pick("運作中", "运行中", "Running"),
            stopped: self.pick("已停止", "已停止", "Stopped"),
            system: self.pick("系統代理", "系统代理", "System proxy"),
            nodes: self.pick("節點", "节点", "Nodes"),
            node: self.pick("節點", "节点", "Node"),
            all: self.pick("所有節點…", "所有节点…", "All nodes…"),
            none: self.pick("未選取", "未选择", "None"),
            mode: self.pick("分流模式", "分流模式", "Mode"),
            modes: [
                self.pick("全域", "全局", "Global"),
                self.pick("規則", "规则", "Rules"),
                self.pick("直連", "直连", "Direct"),
            ],
            core: self.pick("代理核心", "代理核心", "Core"),
            traffic: self.pick("流量趨勢", "流量趋势", "Traffic"),
            latency: self.pick("測試延遲", "测试延迟", "Test latency"),
            copy: self.pick("複製位址", "复制地址", "Copy address"),
            subs: self.pick("管理訂閱…", "管理订阅…", "Manage subscriptions…"),
            hide: if cfg!(target_os = "macos") {
                self.pick("收至選單列", "收至菜单栏", "Hide to menu bar")
            } else {
                self.pick("隱藏主視窗", "隐藏主窗口", "Hide window")
            },
            quit: self.pick("結束 MimoTrip", "退出 MimoTrip", "Quit MimoTrip"),
        }
    }
}

pub(crate) struct MenuText {
    pub open: &'static str,
    pub start: &'static str,
    pub stop: &'static str,
    pub running: &'static str,
    pub stopped: &'static str,
    pub system: &'static str,
    pub nodes: &'static str,
    pub node: &'static str,
    pub all: &'static str,
    pub none: &'static str,
    pub mode: &'static str,
    pub modes: [&'static str; 3],
    pub core: &'static str,
    pub traffic: &'static str,
    pub latency: &'static str,
    pub copy: &'static str,
    pub subs: &'static str,
    pub hide: &'static str,
    pub quit: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_and_preference_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("language");
        assert_eq!(Language::read(&file), Language::Hant);
        for (index, open, mode, automatic) in [
            (0, "開啟 MimoTrip", "規則", "自動選擇"),
            (1, "打开 MimoTrip", "规则", "自动选择"),
            (2, "Open MimoTrip", "Rules", "Automatic"),
        ] {
            let lang = Language::from_index(index).unwrap();
            lang.write(&file).unwrap();
            let menu = Language::read(&file).menu();
            assert_eq!(menu.open, open);
            assert_eq!(menu.modes[1], mode);
            assert_eq!(lang.core(Default::default()), automatic);
            for label in [
                menu.open,
                menu.start,
                menu.stop,
                menu.running,
                menu.stopped,
                menu.system,
                menu.nodes,
                menu.node,
                menu.all,
                menu.none,
                menu.mode,
                menu.core,
                menu.traffic,
                menu.latency,
                menu.copy,
                menu.subs,
                menu.hide,
                menu.quit,
            ]
            .into_iter()
            .chain(menu.modes)
            {
                assert!(!label.is_empty() && !label.contains(['\n', '\t', '\0']));
                if index == 2 {
                    assert!(!label.chars().any(|c| ('一'..='鿿').contains(&c)))
                }
            }
        }
        fs::write(&file, b"unknown").unwrap();
        assert_eq!(Language::read(&file), Language::Hant);
        assert!(Language::from_index(3).is_none());
    }
}
