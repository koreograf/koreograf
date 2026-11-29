use proptest::prelude::*;

use super::*;

fn describe(error: ApiError) -> String {
    match error {
        ApiError::BadRequest(message) => format!("{}:{:?}", message.key, message.vars),
        other => format!("{other:?}"),
    }
}

proptest! {
    #[test]
    fn non_admins_get_the_same_error_for_a_denied_and_a_missing_path(
        is_admin in any::<bool>(),
    ) {
        let not_directory = describe(project_path_error(
            runner::ProjectPathError::NotDirectory,
            is_admin,
        ));
        let denied = describe(project_path_error(runner::ProjectPathError::Denied, is_admin));
        let admins_only = describe(project_path_error(
            runner::ProjectPathError::AdminsOnly,
            is_admin,
        ));

        if is_admin {
            prop_assert_eq!(
                not_directory.as_str(),
                "the_project_path_is_not_a_directory:{}"
            );
            prop_assert_eq!(denied.as_str(), "the_project_path_is_not_allowed:{}");
        } else {
            prop_assert_eq!(not_directory.as_str(), denied.as_str());
            prop_assert_eq!(not_directory.as_str(), "the_project_path_is_not_allowed:{}");
        }
        prop_assert_eq!(
            admins_only.as_str(),
            "path_projects_are_limited_to_administrators:{}"
        );
        prop_assert!(!not_directory.contains([' ', '\n', '\0']));
    }
}
