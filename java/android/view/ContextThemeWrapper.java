// SPDX-License-Identifier: GPL-3.0-only
package android.view;
import android.content.Context;
import android.content.ContextWrapper;

public class ContextThemeWrapper extends ContextWrapper {
    private android.content.res.Resources.Theme theme;
    private int themeId;
    private LayoutInflater inflater;
    private android.content.res.Configuration overrideConfiguration;
    private android.content.res.Resources overrideResources;
    @Override public Object getSystemService(String name){if(LAYOUT_INFLATER_SERVICE.equals(name)){if(inflater==null)inflater=LayoutInflater.from(getBaseContext()).cloneInContext(this);return inflater;}return super.getSystemService(name);}
    public ContextThemeWrapper() { super(null); }
    public ContextThemeWrapper(Context base, int theme) {
        super(base);
        if (theme != 0) setTheme(theme);
    }
    public ContextThemeWrapper(Context base, android.content.res.Resources.Theme theme) {
        super(base);
        if (theme == null || theme.getResources() != getResources()) throw new IllegalArgumentException("Theme resource manager mismatch");
        this.theme = theme;
    }
    public void applyOverrideConfiguration(android.content.res.Configuration overrideConfiguration) {
        if (overrideResources != null) throw new IllegalStateException("getResources() or getAssets() has already been called");
        if (this.overrideConfiguration != null) throw new IllegalStateException("Override configuration has already been set");
        this.overrideConfiguration = new android.content.res.Configuration(overrideConfiguration);
    }
    @Override public android.content.res.Resources getResources() {
        if (overrideResources == null && overrideConfiguration != null) {
            overrideResources = super.getResources().shirazWithConfiguration(overrideConfiguration);
        }
        return overrideResources != null ? overrideResources : super.getResources();
    }
    @Override public void setTheme(int id) {
        if (id == themeId) return;
        getTheme().applyStyle(id, true); themeId = id;
    }
    @Override public android.content.res.Resources.Theme getTheme() {
        if (theme == null) {
            android.content.res.Resources.Theme initial = getResources().newTheme();
            initial.setTo(super.getTheme()); theme = initial;
        }
        return theme;
    }
    public int getThemeResId() { return themeId; }
}
