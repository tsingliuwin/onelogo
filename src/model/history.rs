//! 快照式撤销/重做：文档很小（几十个图形），整份克隆最简单也最不容易出错。

use crate::model::document::Document;

#[derive(Clone, Debug, Default)]
pub struct History {
    undo: Vec<Document>,
    redo: Vec<Document>,
    limit: usize,
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            limit,
        }
    }

    /// 在执行修改之前调用，保存当前状态。
    pub fn record(&mut self, doc_before: Document) {
        self.redo.clear();
        self.undo.push(doc_before);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
    }

    /// 撤回最近一次 record（命令最终没有改动文档时使用）。
    pub fn pop_last_record(&mut self) {
        self.undo.pop();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, current: Document) -> Option<Document> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        Some(prev)
    }

    pub fn redo(&mut self, current: Document) -> Option<Document> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
