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
    let budget = principal.monthly_budget_usd?;
    let unavailable = || {
        (
            "Cloud budget could not be verified; using local models only.".into(),
            "budget.unavailable".into(),
        )
    };
    let Some(store) = store else {
        return Some(unavailable());
    };
    if !budget.is_finite()
        || budget < 0.0
        || (principal.api_key_id.is_none() && principal.user_id.is_none())
    {
        return Some(unavailable());
    }
    if let Some(key_id) = &principal.api_key_id {
        match store.month_spend(key_id).await {
            Ok(spend) if spend >= budget => {
                return Some((
                    "Monthly cloud budget for this API key is used up.".into(),
                    "key.budget".into(),
                ));
            }
            Ok(_) => {}
            Err(error) => {
                tracing::error!("Could not verify API key budget: {error}");
                return Some(unavailable());
            }
        }
    }
    if let Some(user_id) = &principal.user_id {
        match store.user_month_spend(user_id).await {
            Ok(spend) if spend >= budget => {
                return Some((
                    "Your monthly cloud budget is used up.".into(),
                    "user.budget".into(),
                ));
            }
            Ok(_) => {}
            Err(error) => {
                tracing::error!("Could not verify user budget: {error}");
                return Some(unavailable());
            }
        }
    }
    None
}
