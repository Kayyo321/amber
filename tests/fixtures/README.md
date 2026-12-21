# Test fixtures

`state-v1.tar` is a format 1 state directory, written by the Amber of commit `5e8eefa` on a real mount:
ten revisions of six paths (two captures, a preimage and a capture, a delete, a move, and an atomic
save). The rows that tie it to its backing tree were removed afterwards, so that a test can mount it
over any directory. `tests/review_test.sh` upgrades it and checks that nothing in it changed.
