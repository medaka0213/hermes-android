package io.github.medaka0213.hermes;

import org.junit.Test;
import static org.junit.Assert.*;

public class WebappTest {
    @Test public void acceptsHostPortAndLoginPage() {
        assertEquals("https://home.example.org", Webapp.address("  Home.Example.org/  "));
        assertEquals("https://home.example.org:9443", Webapp.address("home.example.org:9443"));
        assertEquals("https://home.example.org", Webapp.address("HTTPS://home.example.org:443/login?next=%2F"));
        assertEquals("https://10.1.2.3:9120", Webapp.address("https://10.1.2.3:9120/login"));
        assertEquals("https://[fd00::42]:9000", Webapp.address("https://[fd00::42]:9000"));
    }

    @Test public void rejectsAmbiguousOrPrivateLoginLinksBeforeNetworkOrStorage() {
        for (String input : new String[]{"", "http://host.test", "ws://host.test", "wss://host.test/ws",
                "https://", "file:///path", "https://localhost", "127.0.0.1:9120", "0.0.0.0", "[::1]",
                "127.1", "2130706433", "0x7f000001", "https://user:pwd@home.test", "https://home.test@other.test",
                "https://home.test?token=abc", "https://home.test/#secret", "https://home.test/login?next=//other.test",
                "https://home.test:0", "home.test:65536", "home.test:", "home.test/api", "home.test/v1",
                "home.test/abc", "home.test\\@other.test", "home.test\nother.test", "https://%68ome.test"}) {
            assertThrows(input, IllegalArgumentException.class, () -> Webapp.address(input));
        }
    }

    @Test public void onlyRecognizesInteractiveSignInAndDoesNotFollowRedirects() {
        assertEquals(Webapp.Result.READY, Webapp.classify(200, "{\"providers\":[{\"name\":\"basic\",\"display_name\":\"Password\",\"supports_password\":true}]}"));
        assertEquals(Webapp.Result.NO_LOGIN, Webapp.classify(200, "{\"providers\":[]}"));
        assertEquals(Webapp.Result.NO_LOGIN, Webapp.classify(200,
                "{\"providers\":[{\"name\":\"oidc\",\"display_name\":\"SSO\",\"supports_password\":false}]}"));
        for (String body : new String[]{"<html>login</html>", "{}", "{\"providers\":[{}]}", "{\"providers\":[null]}"}) {
            assertEquals(Webapp.Result.NOT_WEBAPP, Webapp.classify(200, body));
        }
        assertEquals(Webapp.Result.REDIRECT, Webapp.classify(302, ""));
        assertEquals(Webapp.Result.DENIED, Webapp.classify(403, ""));
        assertEquals(Webapp.Result.NOT_WEBAPP, Webapp.classify(404, ""));
        assertEquals(Webapp.Result.SERVER, Webapp.classify(503, ""));
    }
}
