package io.github.medaka0213.hermes;

import java.util.UUID;
import java.util.function.Consumer;
import java.util.function.Supplier;
import org.json.JSONException;
import org.json.JSONObject;
import static io.github.medaka0213.hermes.Gateway.fields;

/** {@code session.mutate}, the gateway's one verb for rename, archive, delete, branch and compress. */
final class SessionMutation {
    private SessionMutation() {}

    /**
     * @param refusal the data of the last refused call, which carries the current fences
     * @param generation -1 for operations that are not fenced on the execution generation
     */
    static void run(Room.Rpc rpc, Supplier<JSONObject> refusal, String session, String operation, JSONObject payload,
            long revision, long generation, Consumer<JSONObject> done) {
        send(rpc, refusal, session, operation, payload, revision, generation, true, done);
    }

    private static void send(Room.Rpc rpc, Supplier<JSONObject> refusal, String session, String operation,
            JSONObject payload, long revision, long generation, boolean retry, Consumer<JSONObject> done) {
        JSONObject params = fields("session_id", session, "request_id", UUID.randomUUID().toString(),
                "expected_revision", Math.max(0L, revision), "operation", operation, "payload", payload);
        if (generation >= 0) {
            try { params.put("expected_generation", generation); }
            catch (JSONException impossible) { throw new IllegalStateException(impossible); }
        }
        rpc.call("session.mutate", params, result -> {
            // A stale fence is refused together with the current one, so send once more with that.
            JSONObject data = result == null && retry ? refusal.get() : null;
            if (data != null && data.has("revision")) {
                send(rpc, refusal, session, operation, payload, data.optLong("revision"),
                        generation < 0 ? -1 : data.optLong("execution_generation", generation), false, done);
            } else done.accept(result);
        });
    }
}
