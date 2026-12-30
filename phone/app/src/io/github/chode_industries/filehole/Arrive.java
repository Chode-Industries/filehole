package io.github.chode_industries.filehole;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.Toast;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** Takes a tapped or shared link, hands it to the start screen and disappears. Nothing is opened until the person presses Join. */
public final class Arrive extends Activity {
  private static final Pattern LINK = Pattern.compile("(?:filehole:|https://)[^\\s<>\"'“”]{0,300}#k=[^\\s<>\"'“”]{1,300}");

  static String find(CharSequence text) {
    if (text == null) return null;
    Matcher m = LINK.matcher(text.subSequence(0, Math.min(8000, text.length())));
    return m.find() ? m.group() : null;
  }

  @Override protected void onCreate(Bundle state) {
    super.onCreate(state);
    Intent i = getIntent();
    String link = find(Intent.ACTION_VIEW.equals(i.getAction()) ? i.getDataString() : i.getCharSequenceExtra(Intent.EXTRA_TEXT));
    setIntent(new Intent());
    if (link == null) Toast.makeText(this, R.string.no_link, Toast.LENGTH_LONG).show();
    else {
      Main.tapped = link;
      startActivity(Main.front(this));
    }
    finish();
  }
}
