// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) Tír contributors.
using UnrealBuildTool;

public class TirBridge : ModuleRules
{
	public TirBridge(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;

		PublicDependencyModuleNames.AddRange(new string[]
		{
			"Core",
			"CoreUObject",
			"Engine",
			"DeveloperSettings",
			"Json",
		});

		PrivateDependencyModuleNames.AddRange(new string[]
		{
			"ApplicationCore",
			"AssetRegistry",
			"AssetTools",
			"EditorFramework",
			"EditorScriptingUtilities",
			"EditorSubsystem",
			"ImageCore",
			"InputCore",
			"Landscape",
			"LandscapePatch",
			"MaterialEditor",
			"Projects",
			"PropertyEditor",
			"Slate",
			"SlateCore",
			"ToolMenus",
			"UnrealEd",
		});

		// Only IPythonScriptPlugin.h (an interface found through the module manager) is used.
		PrivateIncludePathModuleNames.Add("PythonScriptPlugin");
	}
}
