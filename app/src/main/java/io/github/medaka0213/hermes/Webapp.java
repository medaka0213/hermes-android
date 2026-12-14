package io.github.medaka0213.hermes;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.InetAddress;
import java.net.URI;
import java.net.URISyntaxException;
import java.net.SocketTimeoutException;
import java.net.UnknownHostException;
import java.nio.charset.StandardCharsets;
import java.util.Locale;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLException;

/** Anonymous discovery only. Do not request credentials for unsupported providers. */
final class Webapp {
    enum Result { READY, NO_LOGIN, NOT_WEBAPP, REDIRECT, DENIED, SERVER, DNS, TLS, TIMEOUT, OFFLINE }

    static final class InvalidAddress extends IllegalArgumentException {
        enum Reason { EMPTY, HTTPS, LOCAL, ROOT, INVALID }
        final Reason reason;
        InvalidAddress(Reason reason) { this.reason = reason; }
    }

    /** Accept a bare hostname or HTTPS origin, including the Webapp's ordinary login redirect. */
    static String address(String input) {
        String value = input.trim();
        if (value.isEmpty()) throw new InvalidAddress(InvalidAddress.Reason.EMPTY);
        if (value.length() > 512 || value.startsWith("//")) throw invalid();
        if (!value.contains("://")) value = "https://" + value;
        URI uri;
        try {
            uri = new URI(value);
        } catch (URISyntaxException e) {
            throw invalid();
        }
        if (!"https".equalsIgnoreCase(uri.getScheme())) throw new InvalidAddress(InvalidAddress.Reason.HTTPS);
        String host = uri.getHost();
        int port = uri.getPort();
        if (host == null || host.isEmpty() || uri.getRawUserInfo() != null || port == 0 || port > 65535 || port < -1) throw invalid();
        host = host.toLowerCase(Locale.ROOT);
        String authority = host + (port == -1 ? "" : ":" + port);
        if (!authority.equalsIgnoreCase(uri.getRawAuthority()) || host.contains("%")) throw invalid();
        String path = uri.getRawPath();
        String query = uri.getRawQuery();
        boolean login = "/login".equals(path);
        if (uri.getRawFragment() != null || !("".equals(path) || "/".equals(path) || login)
                || (query != null && !(login && ("next=/".equals(query) || "next=%2F".equalsIgnoreCase(query))))) {
            throw new InvalidAddress(InvalidAddress.Reason.ROOT);
        }
        checkHost(host);
        return "https://" + (port == 443 ? host : authority);
    }

    private static InvalidAddress invalid() { return new InvalidAddress(InvalidAddress.Reason.INVALID); }

    private static void checkHost(String host) {
        if (host.equals("localhost") || host.endsWith(".localhost")) throw new InvalidAddress(InvalidAddress.Reason.LOCAL);
        if (host.startsWith("[")) {
            // A parsed IPv6 literal only; never do a DNS lookup on the UI thread.
            try {
                InetAddress ip = InetAddress.getByName(host.substring(1, host.length() - 1));
                if (ip.isAnyLocalAddress() || ip.isLoopbackAddress()) throw new InvalidAddress(InvalidAddress.Reason.LOCAL);
            } catch (UnknownHostException e) {
                throw invalid();
            }
            return;
        }
        if (host.length() > 253 || host.endsWith(".")) throw invalid();
        String[] labels = host.split("\\.", -1);
        if (labels[labels.length - 1].matches("(?:[0-9]+|0x[0-9a-f]*)")) {
            if (labels.length != 4) throw invalid();
            for (String part : labels) {
                if (!part.matches("0|[1-9][0-9]{0,2}") || Integer.parseInt(part) > 255) throw invalid();
            }
            if (labels[0].equals("127") || labels[0].equals("0")) throw new InvalidAddress(InvalidAddress.Reason.LOCAL);
        } else {
            for (String part : labels) {
                if (!part.matches("[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?")) throw invalid();
            }
        }
    }

    static Result check(String origin) {
        HttpsURLConnection request = null;
        try {
            URI uri = URI.create(address(origin) + "/api/auth/providers");
            request = (HttpsURLConnection) uri.toURL().openConnection();
            request.setInstanceFollowRedirects(false);
            request.setConnectTimeout(5000);
            request.setReadTimeout(5000);
            request.setUseCaches(false);
            request.setRequestProperty("Accept", "application/json");
            int code = request.getResponseCode();
            if (code != 200) return classify(code, "");
            try (InputStream in = request.getInputStream(); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                byte[] part = new byte[2048];
                int size;
                while ((size = in.read(part)) != -1) {
                    if (out.size() + size > 65536) return Result.NOT_WEBAPP;
                    if (Thread.currentThread().isInterrupted()) return Result.TIMEOUT;
                    out.write(part, 0, size);
                }
                return classify(code, out.toString(StandardCharsets.UTF_8.name()));
            }
        } catch (SSLException e) {
            return Result.TLS;
        } catch (UnknownHostException e) {
            return Result.DNS;
        } catch (SocketTimeoutException e) {
            return Result.TIMEOUT;
        } catch (IOException | SecurityException e) {
            return Result.OFFLINE;
        } finally {
            if (request != null) request.disconnect();
        }
    }

    static Result classify(int status, String body) {
        if (status >= 300 && status < 400) return Result.REDIRECT;
        if (status == 401 || status == 403) return Result.DENIED;
        if (status >= 500 || status == 429) return Result.SERVER;
        if (status != 200) return Result.NOT_WEBAPP;
        try {
            JSONArray options = new JSONObject(body).getJSONArray("providers");
            if (options.length() == 0) return Result.NO_LOGIN;
            boolean recognized = false;
            for (int i = 0; i < options.length(); i++) {
                JSONObject p = options.getJSONObject(i);
                if (p.opt("name") instanceof String && !p.getString("name").trim().isEmpty()
                        && p.opt("display_name") instanceof String && p.opt("supports_password") instanceof Boolean) {
                    if ("basic".equals(p.getString("name")) && p.getBoolean("supports_password")) return Result.READY;
                    recognized = true;
                }
            }
            if (recognized) return Result.NO_LOGIN;
        } catch (JSONException ignored) {
            // Not a Webapp login response. Never display the raw body or URL.
        }
        return Result.NOT_WEBAPP;
    }
}
