// Shared by reboot and native Activity teardown. Host callbacks and package
// tables must remain valid until every owned runtime object has been released.
#include "user_files.h"
static void release_runtime(void) {
  dg_user_reset();
  if (!booted) return;
  dg_stop_sounds(&director);
  if (dg_p_d5(&director.profile) || dg_p_d10(&director.profile)) {
    close_videos();
    if (dg_p_d10(&director.profile))
      close_flash_audio();
  }
  wc_release(&compositor);
  if (dg_p_d10(&director.profile)) {
    dg_linked_dispose(&director);
    dg_films_dispose(&director);
    dg_images_dispose(&director);
  }
  if (dg_p_d5(&director.profile)) {
    free(director.suspended_stage);
    director.suspended_stage = NULL;
  }
  booted = false;
}

void d64_shutdown(void) {
  release_runtime();
  memset(&director, 0, sizeof(director));
  memset(&values, 0, sizeof(values));
  dg_package_free(&package);
  dg_registry = NULL;
  dg_registry_count = global_count = 0;
  global_names = NULL;
  lv_use_symbols((lb_symbol_table_t){0});
  package_error[0] = 0;
  host = (web_host_t){0};
}
