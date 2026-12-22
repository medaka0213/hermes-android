//! Why the Gateway refused something, in words. It answers with codes such as `session_busy`, which
//! say nothing to the reader.

/// The codes with a sentence of their own.
const REASONS: [(&str, &str); 41] = [
    ("invalid_params", "このサーバーでは使えない要求です。サーバーの更新が必要かもしれません"),
    ("permission_denied", "この操作は許可されていません"),
    ("not_found", "見つかりません。削除されたか、別のプロフィールにあります"),
    ("session_not_found", "会話が見つかりません。削除されたか、別のプロフィールにあります"),
    ("profile_mismatch", "別のプロフィールの会話です"),
    ("admission_conflict", "別の操作と重なりました。もう一度試してください"),
    ("idempotency_conflict", "別の操作と重なりました。もう一度試してください"),
    ("storage_unavailable", "サーバーの保存先を使えません"),
    ("stale_generation", "会話の状態が変わりました。もう一度試してください"),
    ("revision_conflict", "ほかの画面で変更されました。もう一度試してください"),
    ("revision_mismatch", "ほかの画面で変更されました。もう一度試してください"),
    ("runtime_draining", "サーバーが終了または再起動の途中です。少し待ってから試してください"),
    ("runtime_unavailable", "サーバーの準備ができていません。少し待ってから試してください"),
    ("runtime_coordination_required", "ほかの場所で実行中のため、ここからは操作できません"),
    ("unknown_execution", "その実行はもう終わっています"),
    ("launch_credentials_unavailable", "サーバーに認証情報が設定されていません"),
    ("session_busy", "会話が実行中です。終わってから、もう一度試してください"),
    ("session_idle", "会話は実行中ではありません"),
    ("session_read_only", "この会話は読み取り専用です"),
    ("session_has_children", "この会話から分かれた会話が残っています"),
    ("session_archived", "この会話はアーカイブされています"),
    ("unsupported_command", "このコマンドには対応していません"),
    ("command_unavailable", "このコマンドは今は使えません"),
    ("unknown_command", "そのコマンドはありません"),
    ("model_resolution_failed", "モデルを利用できません。別のモデルを選んでください"),
    ("provider_reauth_required", "プロバイダーへの再ログインが必要です。サーバー側で認証してください"),
    ("steer_unavailable", "今は方針を変更できません"),
    ("cwd_unavailable", "作業フォルダーが見つかりません"),
    ("workspace_unavailable", "作業フォルダーを使えません"),
    ("compression_failed", "会話を要約できませんでした"),
    ("invalid_project", "プロジェクトが見つかりません"),
    ("invalid_title", "その名前は使えません"),
    ("export_too_large", "会話が大きすぎます"),
    ("request_too_large", "内容が大きすぎます"),
    ("unknown_skill", "そのスキルはありません"),
    ("unsupported_operation", "このサーバーは、この操作に対応していません"),
    ("method_not_found", "このサーバーは、この操作に対応していません"),
    ("use_session_mutation_model", "このサーバーは、この方法でのモデル変更に対応していません"),
    ("unauthorized", "サインインし直してください"),
    ("rate_limited", "要求が多すぎます。少し待ってから試してください"),
    ("internal_error", "サーバーでエラーが起きました"),
];

/// A refusal in words. Words that came already are kept; an unknown code is named as one, so that
/// it can still be reported.
pub fn say(reason: &str) -> String {
    let reason = reason.trim();
    // `code: detail` is the code.
    let code = reason.split(':').next().unwrap_or(reason).trim();
    if let Some((_, words)) = REASONS.iter().find(|(known, _)| *known == code) {
        return (*words).to_string();
    }
    let is_code = !code.is_empty() && code.contains('_') && code.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if is_code { format!("予期しないエラー、コード {code}") } else { reason.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_said_in_words_and_words_are_kept() {
        assert!(say("session_busy").contains("実行中"));
        assert!(say("session_busy: turn 3").contains("実行中"));
        assert_eq!(say("brand_new_code"), "予期しないエラー、コード brand_new_code");
        assert_eq!(say("Gateway が時間内に応答しませんでした"), "Gateway が時間内に応答しませんでした");
        assert_eq!(say("Model is offline"), "Model is offline");
    }

    #[test]
    fn no_code_is_listed_twice() {
        let mut codes: Vec<_> = REASONS.iter().map(|(code, _)| code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), REASONS.len());
    }
}
