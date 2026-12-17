use super::*;
use crate::activity::{parse_reactions, parse_views};
use locket_api::profile::{ProfileField, capability};

pub(super) enum Query {
    User,
    Page(Option<Cursor>),
    Widget(String),
    Activity(Source, Option<i64>),
    Save(String, String),
}
impl Worker {
    pub(super) fn profile_request(&self, k: RequestKey, query: Query) {
        if !self.exports.same(&k.session) || !k.active() {
            return;
        }
        let (Some(users), Some(uid)) = (self.users.clone(), self.st.uid.clone()) else {
            return;
        };
        let client = self.client.clone();
        let out = self.out.clone();
        tokio::spawn(async move {
            if !k.active() {
                return;
            }
            let limit = Duration::from_secs(12);
            let result = match query {
                Query::User => {
                    let _ = users.send(users::Request::Profile(k));
                    return;
                }
                Query::Widget(author) => {
                    let items =
                        tokio::time::timeout(limit, client.history_page(None, Some(&author)))
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .map(|(items, _)| items)
                            .filter(|items| items.iter().all(|m| m.user == author));
                    Event::WidgetHistory(k.clone(), items)
                }
                Query::Page(cursor) => {
                    let page = tokio::time::timeout(
                        limit,
                        client.history_page(cursor.as_ref(), Some(&uid)),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .filter(|(items, _)| items.iter().all(|m| m.user == uid));
                    Event::ProfilePage(k.clone(), page)
                }
                Query::Activity(source, updated_ms) => {
                    let Some(id) = k.moment.as_deref() else {
                        return;
                    };
                    let rows = tokio::time::timeout(limit, async {
                        match source {
                            Source::Views => {
                                parse_views(&client.moment_views(id, updated_ms).await.ok()?)
                            }
                            Source::Reactions => {
                                parse_reactions(&client.moment_reactions(id).await.ok()?)
                            }
                        }
                    })
                    .await
                    .ok()
                    .flatten();
                    Event::Activity(k.clone(), source, rows)
                }
                Query::Save(f, l) => {
                    if !capability(ProfileField::Name).allows_save() {
                        return;
                    }
                    let confirmed = matches!(
                        tokio::time::timeout(limit, client.change_name(&f, &l)).await,
                        Ok(Ok(()))
                    );
                    let _ = users.send(users::Request::ReadBack(k, confirmed.then_some((f, l))));
                    return;
                }
            };
            if k.active() {
                out.send(result)
            }
        });
    }
}
