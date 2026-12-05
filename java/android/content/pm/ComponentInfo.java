// SPDX-License-Identifier: GPL-3.0-only
package android.content.pm;
/** Loaded component identity and enabled-state metadata. */
public class ComponentInfo extends PackageItemInfo {
 public ApplicationInfo applicationInfo;
 public String processName;
 public int descriptionRes;
 public boolean enabled=true,exported,directBootAware;
 public boolean isEnabled(){return enabled&&applicationInfo!=null&&applicationInfo.enabled;}
 public final int getIconResource(){return icon!=0?icon:(applicationInfo!=null?applicationInfo.icon:0);}
 @Override protected ApplicationInfo getApplicationInfo(){return applicationInfo;}
}
