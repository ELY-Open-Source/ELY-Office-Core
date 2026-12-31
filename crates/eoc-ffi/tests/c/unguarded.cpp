// Must not compile: the callback does not promise to keep its exceptions.
#include "eoc.h"

static eoc_status EOC_CALL callback(void *, const eoc_event *) { return EOC_OK; }

eoc_event_fn assigned = callback;
