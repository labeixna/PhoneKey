use unicode_segmentation::UnicodeSegmentation;

use crate::input::TextInjector;
use crate::protocol::SpecialKey;

/// 書記素クラスタ単位の差分同期エンジン。
/// スマホ側の未確定文字 (composing) をPC画面にリアルタイム反映する。
#[derive(Default)]
pub struct ComposingSync {
    composing_buffer: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DiffOps {
    pub backspaces: usize,
    pub insert_text: String,
}

impl ComposingSync {
    pub fn new() -> Self {
        Self {
            composing_buffer: String::new(),
        }
    }

    pub fn reset(&mut self) {
        self.composing_buffer.clear();
    }

    /// 現在の `composing_buffer` から `target` へ遷移するための最小差分を計算する。
    pub fn compute_diff(current: &str, target: &str) -> DiffOps {
        let cur_graphemes: Vec<&str> = current.graphemes(true).collect();
        let tgt_graphemes: Vec<&str> = target.graphemes(true).collect();

        let common_prefix = cur_graphemes
            .iter()
            .zip(tgt_graphemes.iter())
            .take_while(|(a, b)| a == b)
            .count();

        let backspaces = cur_graphemes.len() - common_prefix;
        let insert_text = tgt_graphemes[common_prefix..].concat();

        DiffOps {
            backspaces,
            insert_text,
        }
    }

    fn apply_diff(injector: &dyn TextInjector, diff: &DiffOps) -> Result<(), String> {
        for _ in 0..diff.backspaces {
            injector.press_key(SpecialKey::Backspace)?;
        }
        if !diff.insert_text.is_empty() {
            injector.type_text(&diff.insert_text)?;
        }
        Ok(())
    }

    /// 変換中の未確定テキストを同期する。
    pub fn handle_composing_update(
        &mut self,
        injector: &dyn TextInjector,
        new_text: &str,
        realtime_enabled: bool,
    ) -> Result<(), String> {
        if !realtime_enabled {
            return Ok(());
        }
        let diff = Self::compute_diff(&self.composing_buffer, new_text);
        Self::apply_diff(injector, &diff)?;
        self.composing_buffer = new_text.to_string();
        Ok(())
    }

    /// 確定テキストを反映し、未確定バッファをクリアする。
    pub fn handle_commit(
        &mut self,
        injector: &dyn TextInjector,
        final_text: &str,
        realtime_enabled: bool,
    ) -> Result<(), String> {
        if realtime_enabled {
            let diff = Self::compute_diff(&self.composing_buffer, final_text);
            Self::apply_diff(injector, &diff)?;
            self.composing_buffer.clear();
        } else {
            self.composing_buffer.clear();
            if !final_text.is_empty() {
                injector.type_text(final_text)?;
            }
        }
        Ok(())
    }

    /// 一括送信テキスト（未確定バッファがあれば消してから入力）。
    pub fn handle_bulk_text(
        &mut self,
        injector: &dyn TextInjector,
        text: &str,
    ) -> Result<(), String> {
        self.composing_buffer.clear();
        if !text.is_empty() {
            injector.type_text(text)?;
        }
        Ok(())
    }

    /// 特殊キー送信。
    pub fn handle_key(
        &mut self,
        injector: &dyn TextInjector,
        key: SpecialKey,
    ) -> Result<(), String> {
        // 特殊キーが直接送られた場合は未確定バッファをクリアする
        self.composing_buffer.clear();
        injector.press_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_common_prefix_append() {
        let diff = ComposingSync::compute_diff("あ", "あい");
        assert_eq!(
            diff,
            DiffOps {
                backspaces: 0,
                insert_text: "い".to_string()
            }
        );
    }

    #[test]
    fn test_kanji_conversion() {
        let diff = ComposingSync::compute_diff("あい", "愛");
        assert_eq!(
            diff,
            DiffOps {
                backspaces: 2,
                insert_text: "愛".to_string()
            }
        );
    }

    #[test]
    fn test_commit_identical_is_noop() {
        let diff = ComposingSync::compute_diff("愛", "愛");
        assert_eq!(
            diff,
            DiffOps {
                backspaces: 0,
                insert_text: "".to_string()
            }
        );
    }

    #[test]
    fn test_korean_composition() {
        let diff = ComposingSync::compute_diff("아", "안");
        assert_eq!(
            diff,
            DiffOps {
                backspaces: 1,
                insert_text: "안".to_string()
            }
        );
    }

    #[test]
    fn test_partial_prefix_with_emoji() {
        let diff = ComposingSync::compute_diff("こんにちは😀", "こんにちは🚀");
        assert_eq!(
            diff,
            DiffOps {
                backspaces: 1,
                insert_text: "🚀".to_string()
            }
        );
    }
}
