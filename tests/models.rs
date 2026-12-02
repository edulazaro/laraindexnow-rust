mod common;

use laraindexnow::{Attr, IndexNowServiceProvider, Op, Policy, Record};
use laravel::db;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

use common::{Post, create as application, url};

fn track() -> laraindexnow::Registration<Post> {
    laraindexnow::track::<Post>().url_template("https://example.com/blog/{slug}")
}

fn published() -> Application {
    application(IndexNowServiceProvider::new().track(track().when_holds("status", "published")))
}

fn listed() -> Application {
    application(
        IndexNowServiceProvider::new().track(
            track()
                .when_holds("status", "published")
                .affects(|post: &Post| vec![format!("https://example.com/blog/category/{}", post.title.len())])
                .affects_urls(["https://example.com/blog"]),
        ),
    )
}

fn ignoring() -> Application {
    application(
        IndexNowServiceProvider::new().track(track().when_holds("status", "published").ignoring(["comment_count"])),
    )
}

#[laravel::test(app = published)]
async fn a_post_created_in_the_index_is_submitted(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    create!(Post {
        slug: "two",
        title: "Two"
    })
    .await?;

    fake.assert_submitted(&url("one"));
    fake.assert_not_submitted(&url("two"));
    fake.assert_submitted_count(1);

    Ok(())
}

#[laravel::test(app = published)]
async fn a_post_entering_the_index_is_submitted(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let mut post = create!(Post {
        slug: "one",
        title: "One"
    })
    .await?;

    fake.assert_nothing_submitted();

    update!(post { status: "published" }).await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = published)]
async fn a_content_change_while_indexed_is_submitted(_app: Application) -> laravel::Result<()> {
    let mut post = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    update!(post { title: "Another title" }).await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = published)]
async fn an_ignored_attribute_is_not_a_content_change(_app: Application) -> laravel::Result<()> {
    let mut post = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    // `views` is ignored by the package's configuration.
    update!(post { views: 10 }).await?;

    fake.assert_nothing_submitted();

    // `comment_count` is not, until a registration says so.
    update!(post { comment_count: 3 }).await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = ignoring)]
async fn a_registration_can_ignore_its_own_attributes(_app: Application) -> laravel::Result<()> {
    let mut post = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    update!(post { comment_count: 3 }).await?;

    fake.assert_nothing_submitted();

    update!(post { title: "Another title" }).await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = published)]
async fn leaving_the_index_is_submitted_too(_app: Application) -> laravel::Result<()> {
    let mut post = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    update!(post { status: "draft" }).await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = published)]
async fn a_deleted_post_is_submitted_only_when_it_was_indexed(_app: Application) -> laravel::Result<()> {
    let indexed = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let draft = create!(Post {
        slug: "two",
        title: "Two"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    draft.delete().await?;

    fake.assert_nothing_submitted();

    indexed.delete().await?;

    fake.assert_submitted(&url("one"));

    Ok(())
}

#[laravel::test(app = published)]
async fn a_changed_slug_announces_the_old_and_the_new_url(_app: Application) -> laravel::Result<()> {
    let mut post = create!(Post {
        slug: "old",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    update!(post { slug: "new" }).await?;

    fake.assert_submitted(&url("new"));
    fake.assert_submitted(&url("old"));

    Ok(())
}

#[laravel::test(app = listed)]
async fn the_urls_a_write_affects_go_out_with_it(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;

    fake.assert_submitted(&url("one"));
    fake.assert_submitted("https://example.com/blog");
    fake.assert_submitted("https://example.com/blog/category/3");

    Ok(())
}

#[laravel::test(app = published)]
async fn imports_can_run_without_submissions(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    laraindexnow::without_submissions(async {
        create!(Post {
            slug: "one",
            title: "One",
            status: "published"
        })
        .await
    })
    .await?;

    fake.assert_nothing_submitted();

    Ok(())
}

#[laravel::test(app = published)]
async fn a_rolled_back_write_is_never_submitted(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    let outcome: laravel::Result<()> = db::transaction(async |_tx| {
        create!(Post {
            slug: "one",
            title: "One",
            status: "published"
        })
        .await?;

        Err(laravel::Error::msg("roll back"))
    })
    .await;

    assert!(outcome.is_err());
    fake.assert_nothing_submitted();

    db::transaction(async |_tx| {
        create!(Post {
            slug: "two",
            title: "Two",
            status: "published"
        })
        .await?;

        Ok(())
    })
    .await?;

    fake.assert_submitted(&url("two"));

    Ok(())
}

fn transitions() -> Application {
    application(
        IndexNowServiceProvider::new().track(
            track()
                .when_became("status", "published")
                .when_not_holds("title", "Hidden"),
        ),
    )
}

#[laravel::test(app = transitions)]
async fn a_transition_condition_decides_on_its_own(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let mut post = create!(Post {
        slug: "one",
        title: "One"
    })
    .await?;

    update!(post { title: "Two" }).await?;
    fake.assert_nothing_submitted();

    update!(post { status: "published" }).await?;
    fake.assert_submitted(&url("one"));

    // Already published: editing it is not a transition.
    fake.reset();
    update!(post { title: "Three" }).await?;
    fake.assert_nothing_submitted();

    // Created already published: it became published when it was created.
    create!(Post {
        slug: "two",
        title: "Two",
        status: "published"
    })
    .await?;
    fake.assert_submitted(&url("two"));

    Ok(())
}

fn conditions() -> Application {
    application(
        IndexNowServiceProvider::new().track(
            track()
                .when_in("status", ["published", "featured"])
                .when("published")
                .when_compare("comment_count", Op::Gte, 2_i64)
                .when_not("indexed")
                .when_fn(|record: &Record| record.text("title") != Some("Hidden")),
        ),
    )
}

#[laravel::test(app = conditions)]
async fn conditions_combine_with_and_and_values_with_or(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    create!(Post {
        slug: "a",
        title: "A",
        status: "draft",
        published: true,
        comment_count: 5
    })
    .await?;
    create!(Post {
        slug: "b",
        title: "B",
        status: "featured",
        published: false,
        comment_count: 5
    })
    .await?;
    create!(Post {
        slug: "c",
        title: "C",
        status: "featured",
        published: true,
        comment_count: 1
    })
    .await?;
    create!(Post {
        slug: "d",
        title: "D",
        status: "featured",
        published: true,
        comment_count: 5,
        indexed: true
    })
    .await?;
    create!(Post {
        slug: "e",
        title: "Hidden",
        status: "featured",
        published: true,
        comment_count: 5
    })
    .await?;
    create!(Post {
        slug: "f",
        title: "F",
        status: "featured",
        published: true,
        comment_count: 2
    })
    .await?;
    create!(Post {
        slug: "g",
        title: "G",
        status: "published",
        published: true,
        comment_count: 9
    })
    .await?;

    fake.assert_submitted_count(2);
    fake.assert_submitted(&url("f"));
    fake.assert_submitted(&url("g"));

    Ok(())
}

fn either_route() -> Application {
    application(
        IndexNowServiceProvider::new()
            .track(track().when_left("comment_count", 0_i64).when_holds("published", true))
            .track(
                track()
                    .when_became("published", true)
                    .when_fn(|record: &Record| record.int("comment_count").unwrap_or(0) > 0),
            ),
    )
}

#[laravel::test(app = either_route)]
async fn registrations_combine_with_or(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;

    // Comments arrive last.
    let mut first = create!(Post {
        slug: "first",
        title: "First",
        published: true
    })
    .await?;
    fake.assert_nothing_submitted();
    update!(first { comment_count: 1 }).await?;
    fake.assert_submitted(&url("first"));

    // Approval arrives last.
    let mut second = create!(Post {
        slug: "second",
        title: "Second",
        comment_count: 4
    })
    .await?;
    update!(second { published: true }).await?;
    fake.assert_submitted(&url("second"));

    // A URL both registrations want is submitted once.
    assert_eq!(
        fake.submissions()
            .iter()
            .flat_map(|s| s.urls.clone())
            .filter(|u| *u == url("first"))
            .count(),
        1
    );

    Ok(())
}

fn once() -> Application {
    application(IndexNowServiceProvider::new().track(track().when_not("indexed").when("published").sets("indexed")))
}

#[laravel::test(app = once)]
async fn a_record_is_marked_once_its_url_has_been_handed_over(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let post = create!(Post {
        slug: "one",
        title: "One",
        published: true
    })
    .await?;

    fake.assert_submitted(&url("one"));

    // Quiet: the write that marks it fired no event, so nothing was submitted a second time.
    assert_eq!(fake.submissions().len(), 1);
    assert!(Post::find(post.id).await?.expect("the post").indexed);

    Ok(())
}

struct PostPolicy;

impl Policy<Post> for PostPolicy {
    fn url(&self, post: &Post) -> Option<String> {
        (post.slug != "secret").then(|| url(&post.slug))
    }

    fn when(&self, record: &Record) -> bool {
        record.get("status").matches(&Attr::from("published"))
    }

    fn ignoring(&self) -> Vec<String> {
        vec!["comment_count".to_owned()]
    }

    fn affects(&self, _post: &Post) -> Vec<String> {
        vec!["https://example.com/blog".to_owned()]
    }
}

fn with_policy() -> Application {
    application(IndexNowServiceProvider::new().track(laraindexnow::track::<Post>().policy(PostPolicy)))
}

#[laravel::test(app = with_policy)]
async fn a_policy_carries_the_rules(_app: Application) -> laravel::Result<()> {
    let fake = laraindexnow::fake().await?;
    let mut post = create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;

    fake.assert_submitted(&url("one"));
    fake.assert_submitted("https://example.com/blog");

    fake.reset();
    update!(post { comment_count: 1 }).await?;
    fake.assert_nothing_submitted();

    // A URL the policy declines to give is never submitted.
    fake.reset();
    create!(Post {
        slug: "secret",
        title: "Secret",
        status: "published"
    })
    .await?;
    fake.assert_not_submitted(&url("secret"));

    Ok(())
}

#[laravel::test(app = published)]
async fn query_builder_writes_are_invisible_to_the_observer(_app: Application) -> laravel::Result<()> {
    create!(Post {
        slug: "one",
        title: "One"
    })
    .await?;
    create!(Post {
        slug: "two",
        title: "Two"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    Post::query()
        .update_values(db::Values::new().set("status", "published"))
        .await?;

    fake.assert_nothing_submitted();

    Ok(())
}

#[laravel::test(app = published)]
async fn sync_submits_what_the_observer_could_not_see(app: Application) -> laravel::Result<()> {
    create!(Post {
        slug: "one",
        title: "One"
    })
    .await?;
    create!(Post {
        slug: "two",
        title: "Two"
    })
    .await?;
    create!(Post {
        slug: "draft",
        title: "Draft",
        status: "archived"
    })
    .await?;
    Post::query()
        .filter(Post::slug.ne("draft"))
        .update_values(db::Values::new().set("status", "published"))
        .await?;

    let fake = laraindexnow::fake().await?;

    app.command("indexnow:sync post")
        .await
        .assert_successful()
        .assert_output_contains("Rows read")
        .assert_output_contains("Indexable");

    fake.assert_submitted(&url("one"));
    fake.assert_submitted(&url("two"));
    fake.assert_not_submitted(&url("draft"));

    Ok(())
}

#[laravel::test(app = published)]
async fn sync_dry_run_lists_and_sends_nothing(app: Application) -> laravel::Result<()> {
    create!(Post {
        slug: "one",
        title: "One",
        status: "published"
    })
    .await?;
    let fake = laraindexnow::fake().await?;

    app.command("indexnow:sync Post --dry-run")
        .await
        .assert_successful()
        .assert_output_contains(&url("one"))
        .assert_output_contains("Would submit")
        .assert_output_contains("this was a dry run");

    fake.assert_nothing_submitted();

    Ok(())
}

#[laravel::test(app = once)]
async fn sync_is_resumable_and_a_dry_run_never_marks(app: Application) -> laravel::Result<()> {
    let one = create!(Post {
        slug: "one",
        title: "One"
    })
    .await?;
    Post::query()
        .update_values(db::Values::new().set("published", true))
        .await?;
    let fake = laraindexnow::fake().await?;

    app.command("indexnow:sync post --dry-run").await.assert_successful();
    assert!(!Post::find(one.id).await?.expect("the post").indexed);
    fake.assert_nothing_submitted();

    app.command("indexnow:sync post").await.assert_successful();
    assert!(Post::find(one.id).await?.expect("the post").indexed);
    fake.assert_submitted(&url("one"));

    // Everything is marked now, so the next pass has nothing left.
    app.command("indexnow:sync post")
        .await
        .assert_successful()
        .assert_output_contains("Indexable");
    assert_eq!(fake.submissions().len(), 1);

    Ok(())
}

#[laravel::test(app = published)]
async fn sync_refuses_a_model_that_is_not_tracked(app: Application) {
    app.command("indexnow:sync widget")
        .await
        .assert_failed()
        .assert_error_output_contains("not tracked");
}

#[laravel::test(app = published)]
async fn the_models_command_lists_the_registrations(app: Application) {
    app.command("indexnow:models")
        .await
        .assert_successful()
        .assert_output_contains("Post")
        .assert_output_contains("holds")
        .assert_output_contains("query builder writes");
}

#[laravel::test(app = common::plain)]
async fn the_models_command_says_when_nothing_is_tracked(app: Application) {
    app.command("indexnow:models")
        .await
        .assert_successful()
        .assert_error_output_contains("No models are tracked.");
}

#[laravel::test]
async fn changes_at_without_publishes_at_stops_the_application_from_booting() {
    let error = common::configure(IndexNowServiceProvider::new().track(track().changes_at("content_updated_at")))
        .create()
        .boot()
        .await
        .expect_err("booting should fail")
        .to_string();

    assert!(error.contains("needs publishes_at()"), "{error}");
}

#[laravel::test]
async fn a_registration_without_a_url_stops_the_application_from_booting() {
    let error =
        common::configure(IndexNowServiceProvider::new().track(laraindexnow::track::<Post>().when("published")))
            .create()
            .boot()
            .await
            .expect_err("booting should fail")
            .to_string();

    assert!(error.contains("No IndexNow URL resolver defined for [Post]"), "{error}");
}
