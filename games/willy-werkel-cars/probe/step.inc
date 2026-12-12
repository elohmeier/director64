// Willy's probe step: its controller layer runs before the tick for the web runtime's probe
// (platforms/web/web_runtime.c), which includes it after defining values, director, enter(), find() and the output helpers.
static bool step(int x, int y, unsigned buttons) {
  if (dg_transition_ready(&director)) {
    const dg_movie_t *target;
    if (dg_p_d10(&director.profile)) {
      target=find_path(director.next_movie_path,director.next_movie);
      director.next_movie_path[0]=0;
    } else {
      target=find(director.next_movie);
    }
    if(!enter(target,director.next_movie_frame?director.next_movie_frame:1))return false;
  }
  input_sample_t sample = {.connected=true,.buttons=(uint16_t)buttons};
  if (!dg_session_input(&director,&sample,"05.DXR")) return true;
  bool ok = dg_tick(&director, x, y, (buttons&INPUT_A)!=0, DG_SERVICE_BUDGET);
  dg_update_stage(&director); return ok && !values.failed && !values.script_error_count;
}
