/*
 * Clear PAM_AUTHTOK after a session has been opened.
 *
 * Linux-PAM refuses application-side changes to PAM_AUTHTOK with
 * PAM_BAD_ITEM, so the clear has to happen inside a PAM module.  Running this
 * at the end of the session stack ensures the plaintext password is not kept
 * in the long-lived root session helper until pam_end().
 */
#include <security/pam_modules.h>
#include <stddef.h>

PAM_EXTERN int pam_sm_open_session(pam_handle_t *pamh, int flags,
                                   int argc, const char **argv) {
    (void)flags;
    (void)argc;
    (void)argv;
    (void)pam_set_item(pamh, PAM_AUTHTOK, NULL);
    return PAM_SUCCESS;
}

PAM_EXTERN int pam_sm_close_session(pam_handle_t *pamh, int flags,
                                    int argc, const char **argv) {
    (void)pamh;
    (void)flags;
    (void)argc;
    (void)argv;
    return PAM_SUCCESS;
}
