#if DESKTOP_TESTS
namespace DiveCrate;

internal static class Checks
{
    public static int Run()
    {
        static void Expect(bool condition,string message)
        {
            if (!condition) throw new InvalidOperationException(message);
        }
        Expect(MainWindow.FitSize(1920,1032,1)==(1152,688),"标准窗口尺寸");
        Expect(MainWindow.FitSize(1520,1000,2)==(722,468),"窗口工作区与缩放");
        var paths=new[] { "E:/合成样本/mod.zip", "E:/合成样本/另一个.7z" };
        var drop=JsonSerializer.Deserialize<JsonElement>(HostSession.Encode("import-files",[paths]));
        Expect(drop.S("event")=="import-files" && drop.GetProperty("args")[0][1].ToString()==paths[1],"拖放文件参数");
        var command=JsonSerializer.Deserialize<JsonElement>(HostSession.Encode("toggle-mod",["模组",true]));
        Expect(command.GetProperty("args")[1].GetBoolean(),"开关参数");
        var edits=new FormDraft();
        edits.Edit("enabled","1");
        edits.Edit("name","新名称");
        edits.Edit("choice","2");
        edits.Acknowledge(1);
        Expect(edits.GetValueOrDefault("name","原名")=="新名称" &&
            edits.GetValueOrDefault("choice","0")=="2","迟到的开关回显不能覆盖更新的文本或选择");
        edits.Acknowledge(3);
        Expect(edits.GetValueOrDefault("name","权威值")=="权威值","已确认草稿应该让位给外部变更");
        UpdateTests.Run();
        UpdateDownloadTests.Run();
        using var verified = EmbeddedHost.Open();
        Expect(Path.GetDirectoryName(verified.Name) == Path.Combine(AppContext.BaseDirectory, "Data", "Runtime"), "后台目录");
        var host=HostSession.StartInfo(null,false,verified.Name);
        Expect(Path.IsPathFullyQualified(host.FileName) && File.Exists(host.FileName),"缺少 Rust 资料库程序");
        Expect(host.RedirectStandardInput && host.RedirectStandardOutput && !host.UseShellExecute,"本地管道");
        Console.WriteLine("DiveCrate desktop checks passed");
        return 0;
    }
}

internal sealed partial class MainWindow
{
    readonly string? verifyDirectory = null;
    readonly bool checkEmptyLibrary;
    async Task VerifyEmptyLibrary()
    {
        async Task Wait(Func<bool> ready,string label)
        {
            for (int i=0; i<200 && !ready(); i++) await Task.Delay(30);
            if (!ready()) throw new InvalidOperationException(label);
            await Task.Delay(120);
        }
        try
        {
            await Wait(()=>B("ready") && !B("loading"),"空资料库未打开");
            Act("new-profile");
            await Wait(()=>Modal=="form" && entries.ContainsKey("form:name"),"未打开新建预设表单");
            var box=entries["form:name"];
            box.Focus();
            box.Text="协议验证 · 你好";
            Send("form-finish",true);
            Send("form-finish",true);
            await Wait(()=>!B("loading") && Modal=="" && S("active-name")=="协议验证 · 你好","未正确保存中文预设");
            if(Rows("presets").Count()!=2) throw new InvalidOperationException("重复创建了预设");
            Console.WriteLine("Desktop to host OK");
            Close();
        }
        catch(Exception e)
        {
            Console.Error.WriteLine(e);
            Application.Current.Shutdown(1);
        }
    }
    async Task VerifyPreview(string folder)
    {
        async Task WaitFor(Func<bool> match,string name)
        {
            for(int i=0;i<120 && !match();i++) await Task.Delay(25);
            if(!match())throw new InvalidOperationException("未到达预期界面 "+name);
            await Task.Delay(240);
            SaveView(Path.Combine(folder,name+".png"));
        }
        void Click(string label)
        {
            var target=ViewTree.Descendants(this).OfType<Button>()
                .First(b=>AutomationProperties.GetName(b)==label && b.IsEnabled);
            target.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        }
        try
        {
            await WaitFor(()=>N("total")>0,"home");
            if (Narrow)
            {
                Click("查看 全息作战界面");
                await WaitFor(() => showDetails && S("selected-id") == "hud" && Rows("options").Any(), "options");
                Click("‹ 返回");
                await Task.Delay(160);
            }
            Click("管理预设");
            await WaitFor(()=>Modal=="profiles","profiles");
            CloseDialog();
            await Task.Delay(160);
            Click("+  导入 MOD");
            await WaitFor(()=>Modal=="import","import");
            CloseDialog();
            await Task.Delay(160);
            Click("管理器设置");
            await WaitFor(()=>Modal=="form","preferences");
            Send("form-finish",false);
            await WaitFor(()=>Modal=="","closed");
            foreach (var tab in new[] {1,2,3,4,0})
            {
                Click(labels[tab]);
                await WaitFor(()=>Page==pages[tab],Page==pages[tab]?"again-"+pages[tab]:pages[tab]);
            }
            entries["query"].Focus();
            entries["query"].Text="夜间";
            await WaitFor(() => Rows("modules").Count() == 1 && entries["query"].Text == "夜间"
                && entries["query"].IsKeyboardFocusWithin, "filter");
            Click("查看 夜间能见度");
            await WaitFor(()=>S("selected-id")=="night","details");
            ShowDialogPanel("about");
            await WaitFor(()=>Modal=="about","about");
        }
        catch(Exception e)
        {
            Console.Error.WriteLine(e);
            Application.Current.Shutdown(1);
        }
        finally { Send("shutdown"); }
    }
}
#endif
