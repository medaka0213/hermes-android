package io.github.medaka0213.hermes;

import java.util.LinkedHashSet;

final class Delivery {
    private final LinkedHashSet<String> seen = new LinkedHashSet<>();

    boolean notifyOnce(String event, boolean visible) {
        if (event.isEmpty() || !seen.add(event)) return false;
        if (seen.size() > 256) seen.remove(seen.iterator().next());
        return !visible;
    }
}