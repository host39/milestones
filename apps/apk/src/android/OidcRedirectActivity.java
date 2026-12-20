package app.milestones;

import android.app.Activity;
import android.net.Uri;
import android.os.Bundle;
import net.openid.appauth.AuthorizationManagementActivity;

/** Validates the browser handoff before forwarding it to AppAuth's private activity. */
public final class OidcRedirectActivity extends Activity {
    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        Uri redirect = getIntent().getData();
        if (OidcLogin.receives(redirect)) {
            startActivity(AuthorizationManagementActivity.createResponseHandlingIntent(this, redirect));
        }
        finish();
    }
}
