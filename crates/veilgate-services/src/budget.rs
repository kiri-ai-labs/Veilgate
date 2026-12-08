use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;

pub async fn key_restriction(
    store: Option<&Store>,
    principal: &Principal,
) -> Option<(String, String)> {
    if !principal.allow_cloud {
        return Some((
            "This API key may only use local models.".into(),
            "key.local_only".into(),
        ));
    }
    let (Some(budget), Some(store)) = (principal.monthly_budget_usd, store) else {
        return None;
    };
    if let Some(key_id) = &principal.api_key_id
        && store.month_spend(key_id).await.unwrap_or(0.0) >= budget
    {
        return Some((
            "Monthly cloud budget for this API key is used up.".into(),
            "key.budget".into(),
        ));
    }
    if let Some(user_id) = &principal.user_id
        && store.user_month_spend(user_id).await.unwrap_or(0.0) >= budget
    {
        return Some((
            "Your monthly cloud budget is used up.".into(),
            "user.budget".into(),
        ));
    }
    None
}
